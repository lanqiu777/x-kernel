//! Reusable configuration and credentials. Each session mounts its own plugins.
use crate::{Config, Session, execution::Lease, journal::Step, session::Accounting};
use anyhow::{Context, Result, bail, ensure};
use std::{path::Path, sync::Arc};
use x_agent::{Checkpoint, Message, Snapshot, Status};
use x_model::Request;
use x_tools::{Workspace, WorkspaceRoot};

/// A validated application recipe. Clones share immutable configuration, never
/// a scheduler, a plugin instance or a database connection.
#[derive(Clone)]
pub struct Application {
    pub(crate) extensions: Vec<crate::sdk::Factory>,
    pub(crate) template: Option<Workspace>,
    pub(crate) root: Option<WorkspaceRoot>,
    pub(crate) config: Arc<Config>,
    pub(crate) key: Arc<str>,
    pub(crate) worker_key: Arc<str>,
}

impl Application {
    /// Capture credentials from X_KERNEL_API_KEY and X_KERNEL_WORKER_KEY.
    /// No plugins or network requests are started here.
    pub fn new(config: Config) -> Result<Self> {
        config.plan()?;
        Ok(Self {
            extensions: vec![],
            template: config.workspace.clone(),
            root: None,
            config: Arc::new(config),
            key: std::env::var("X_KERNEL_API_KEY").unwrap_or_default().into(),
            worker_key: std::env::var("X_KERNEL_WORKER_KEY")
                .unwrap_or_default()
                .into(),
        })
    }

    pub(crate) async fn resources(&self) -> Result<crate::Resources> {
        let mut config = (*self.config).clone();
        if self.root.is_some() {
            config.workspace = self.template.clone();
        }
        let mut resources = config.resources(self.root.as_ref()).await?;
        resources.extensions.clone_from(&self.extensions);
        Ok(resources)
    }

    /// The validated settings, excluding both model credentials.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Change only the root model and its options. Never carry the original
    /// root credential to a new endpoint. Explicit worker settings are retained.
    pub fn with_model(
        &self,
        model: x_model::Profile,
        options: x_model::Options,
        key: String,
    ) -> Result<Self> {
        let mut config = (*self.config).clone();
        config.model = model;
        config.options = options;
        config.plan()?;
        Ok(Self {
            config: Arc::new(config),
            key: key.into(),
            ..self.clone()
        })
    }

    /// Derive a local assistant from a tool-free recipe. Only a host should
    /// grant this capability. Team mode has bounded fan-out and no file access.
    pub fn with_chat_tools(&self, team: bool) -> Result<Self> {
        let mut config = (*self.config).clone();
        ensure!(
            config.allow.is_empty()
                && config.servers.is_empty()
                && config.workspace.is_none()
                && !config.team
                && !config.delegate
                && config.roles.is_empty()
                && config.available_skills.is_empty(),
            "chat tools require a plain chat profile"
        );
        config.allow = x_tools::BASIC_TOOLS.map(str::to_owned).into();
        config.team = team;
        config.delegate = team;
        if team {
            config.limits.agents = config.limits.agents.min(8);
            config.limits.depth = config.limits.depth.min(2);
            config.limits.steps = config.limits.steps.min(48);
        }
        config.plan()?;
        Ok(Self {
            config: Arc::new(config),
            ..self.clone()
        })
    }

    /// Disable provider-hosted web search while retaining the selected credentials.
    pub fn without_hosted_search(mut self) -> Result<Self> {
        Arc::make_mut(&mut self.config).options.search = false;
        self.config.plan()?;
        Ok(self)
    }

    /// Override the two independent credentials without mutating the environment.
    pub fn with_keys(mut self, root: String, worker: String) -> Self {
        self.key = root.into();
        self.worker_key = worker.into();
        self
    }

    /// Run a single in-memory team to its final root answer.
    pub async fn run(&self, task: &str) -> Result<String> {
        let state = self.ephemeral(task).await?.run().await?;
        match state.agents.get(&1).context("missing root")?.status.clone() {
            Status::Done(text) => Ok(text),
            other => bail!("root: {other:?}"),
        }
    }

    /// Create an in-memory session. Use session() for crash recovery.
    pub async fn ephemeral(&self, task: &str) -> Result<Session> {
        Session::start(
            self,
            self.resources().await?,
            Snapshot::new(task),
            None,
            None,
        )
        .await
    }

    /// Create a new, exclusively locked checkpoint. Never replaces existing data.
    pub async fn session(&self, checkpoint: impl AsRef<Path>, task: &str) -> Result<Session> {
        let lease = Lease::acquire(checkpoint.as_ref()).await?;
        lease.ensure_new().await?;
        let resources = self.resources().await?;
        let state = Snapshot::new(task);
        let (store, lock) = lease.open()?;
        store.save(&state).await?;
        Session::start(self, resources, state, Some((store, lock)), None).await
    }

    /// Continue pending work or return the saved terminal state without mounting plugins.
    pub async fn resume(&self, checkpoint: impl AsRef<Path>) -> Result<Session> {
        let lease = Lease::acquire(checkpoint.as_ref()).await?;
        let state = lease.restore(None).await?;
        self.continue_session(lease, state).await
    }

    /// The CLI may display a completed checkpoint even if its original profile
    /// no longer exists. An optional task must match before repairing the export.
    pub async fn resume_from_file(
        profile: impl AsRef<Path>,
        checkpoint: impl AsRef<Path>,
        expected: Option<&str>,
    ) -> Result<Session> {
        let lease = Lease::acquire(checkpoint.as_ref()).await?;
        let state = lease.restore(expected).await?;
        if state.complete() {
            return Ok(Session::finished(state));
        }
        Self::from_file(profile)
            .await?
            .continue_session(lease, state)
            .await
    }

    async fn continue_session(&self, lease: Lease, state: Snapshot) -> Result<Session> {
        if state.complete() {
            return Ok(Session::finished(state));
        }
        let resources = self.resources().await?;
        let legacy = !lease.has_db;
        let (store, lock) = lease.open()?;
        if legacy {
            store.save(&state).await?;
        }
        Session::start(self, resources, state, Some((store, lock)), None).await
    }

    /// Queue one more user message on a successfully completed root.
    /// History, children, turn ids and all budgets are retained. Once this
    /// returns, a restart must use resume(), never submit the same input again.
    pub async fn follow_up(&self, checkpoint: impl AsRef<Path>, text: &str) -> Result<Session> {
        ensure!(!text.trim().is_empty(), "empty follow-up");
        let lease = Lease::acquire(checkpoint.as_ref()).await?;
        let mut state = lease.restore(None).await?;
        ensure!(
            state.complete() && state.in_flight.is_empty(),
            "session still active, use resume"
        );
        let root = state.agents.get_mut(&1).context("missing root")?;
        let Status::Done(answer) = &root.status else {
            bail!("only successful sessions accept follow-ups")
        };
        ensure!(lease.has_db, "follow-up requires a session database");
        ensure!(
            state.steps < self.config.limits.steps,
            "step budget exhausted"
        );
        ensure!(
            root.inbox.is_empty(),
            "unexpected messages on completed root"
        );
        let accounting: Accounting = serde_json::from_value(root.memory.clone())?;
        accounting.check(&self.config.policy)?;
        let (store, lock) = lease.open()?;
        store
            .journal
            .check_budget(self.config.policy.quote(Some(&self.config.model))?)
            .await?;
        let history = store
            .journal
            .history(
                Step {
                    agent: 1,
                    turn: root.turns,
                },
                self.config.policy.history_bytes,
                self.config.policy.summary_bytes > 0,
            )
            .await?;
        ensure!(
            history
                .last()
                .and_then(|e| e.reply())
                .is_some_and(|r| &r.text == answer),
            "previous answer unavailable in history budget"
        );
        self.config.model.negotiate(&Request {
            history,
            options: self.config.options.clone(),
            ..Default::default()
        })?;
        let previous = (root.history.len(), answer.clone());
        root.status = Status::Ready;
        root.paused = false;
        root.inbox.push(Message::User(text.to_owned()));
        Session::start(
            self,
            self.resources().await?,
            state,
            Some((store, lock)),
            Some(previous),
        )
        .await
    }
}

impl Application {
    /// Allow time for a human to review proposed operations in this session.
    /// Only the explicit review launcher opts into this longer step deadline.
    /// Individual tool deadlines and the other limits remain in force.
    pub fn with_review_timeout(mut self) -> Self {
        Arc::make_mut(&mut self.config).limits.timeout_ms = 600_000;
        self
    }
}
