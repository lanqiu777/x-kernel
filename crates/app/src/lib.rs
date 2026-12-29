//! Assembly boundary for the reusable kernel, tools, models and team scheduler.
#![forbid(unsafe_code)]
#![deny(missing_docs)]
mod application;
mod budget;
pub use budget::Rate;
mod driver;
mod execution;
mod hooks;
mod journal;
mod library;
mod preflight;
mod profile;
pub mod sdk;
mod session;
mod team;

pub use application::Application;
pub use driver::{ModelDriver, StreamEvent};
pub use execution::Session;
pub use hooks::{DriverHooks, Invocation, Operation};
pub use journal::{Branch, ChatMessage, Durable, Journal, ModelSpan, ToolSpan};
pub use library::Library;
pub use session::{ContextStats, Policy};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::{path::PathBuf, sync::Arc};
use x_agent::{Limits, Runtime};
use x_kernel::{Context, Event, Kernel, Manifest, Plugin};
use x_model::{Client, Models, Options, Profile};
use x_tools::{Registry, ServerConfig, Skills, Tools, WorkspaceRoot, WorkspaceSnapshot};

/// Per-worker restrictions. Tool and skill grants must fit within the host policy.
#[derive(Clone, Default, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct RoleConfig {
    /// Replace the inherited generation options for this role.
    pub options: Option<Options>,
    /// Text appended to the shared instructions when this role runs.
    pub instructions: String,
    /// Subset of registered tool names visible to the worker.
    pub allow: Vec<String>,
    /// Ordered names of skills the worker may load, including explicit dependencies.
    pub skills: Vec<String>,
    /// Allow team coordination when the host has enabled it.
    pub team: bool,
    /// Allow subtask delegation within the remaining nesting depth.
    pub delegate: bool,
}

/// Trusted host recipe. Use [Application::from_file] to resolve relative resource paths.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Provider deployment used by the root and by workers without an override.
    pub model: Profile,
    /// Optional worker deployment, with independent credentials.
    pub worker: Option<Profile>,
    /// Generation defaults for the root and workers without role-specific options.
    #[serde(default)]
    pub options: Options,
    /// Scheduler bounds on steps, agents, depth, concurrency, mailboxes and time.
    #[serde(default)]
    pub limits: Limits,
    /// Ordinary tools the host authorizes for this application.
    #[serde(default)]
    pub allow: Vec<String>,
    /// Trusted MCP subprocesses to launch when the kernel mounts.
    #[serde(default)]
    pub servers: Vec<ServerConfig>,
    /// Files available by alias in the read-only workspace snapshot.
    pub workspace: Option<x_tools::Workspace>,
    /// Base instructions shared by the agents.
    #[serde(default)]
    pub instructions: String,
    /// Skill documents to include eagerly for agents without a role override.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Directory containing trusted skill manifests and references.
    pub skill_root: Option<PathBuf>,
    /// Names available for on-demand loading by agents without a role override.
    #[serde(default)]
    pub available_skills: Vec<String>,
    /// Context limits, usage admission and optional model pricing.
    #[serde(default)]
    pub policy: Policy,
    /// Generation count allowed within one scheduler step, including tool continuations.
    #[serde(default = "rounds")]
    pub max_calls: usize,
    /// Permit delegation while within the scheduler's depth bound.
    #[serde(default)]
    pub delegate: bool,
    /// Expose team operations such as messaging, joining and inspecting agents.
    #[serde(default)]
    pub team: bool,
    /// Named child roles used to restrict workers and select their instructions.
    #[serde(default)]
    pub roles: BTreeMap<String, RoleConfig>,
}
fn rounds() -> usize {
    8
}

struct Resources {
    extensions: Vec<sdk::Factory>,
    config: Config,
    library: Library,
    workspace: Option<WorkspaceSnapshot>,
}

impl Config {
    /// Replace the installed graph and return the old generation for cleanup.
    /// Shared budgets require [Config::mount_with_journal].
    pub async fn mount(
        self,
        kernel: &mut Kernel,
        key: String,
    ) -> Result<Option<x_kernel::Generation>> {
        self.mount_with_journal(kernel, key, None).await
    }
    /// Mount the graph with an optional journal shared by one team.
    /// Callers own exclusive access to the journal and must shut down
    /// any returned generation.
    pub async fn mount_with_journal(
        self,
        kernel: &mut Kernel,
        key: String,
        journal: Option<Journal>,
    ) -> Result<Option<x_kernel::Generation>> {
        let worker_key = std::env::var("X_KERNEL_WORKER_KEY").unwrap_or_default();
        self.resources(None)
            .await?
            .assemble(kernel, key, worker_key, journal)
            .await
    }

    async fn resources(mut self, root: Option<&WorkspaceRoot>) -> Result<Resources> {
        self.plan()?;
        let mut library = Library::default();
        if !self.skills.is_empty()
            || !self.available_skills.is_empty()
            || self.roles.values().any(|r| !r.skills.is_empty())
        {
            let path = self.skill_root.as_deref().context("missing skill_root")?;
            let catalog = Skills::discover(path)
                .await
                .with_context(|| format!("cannot load skills from {}", path.display()))?;
            for name in catalog.order(&self.skills)? {
                library.shared.push('\n');
                library.shared.push_str(&catalog.load(&name).await?);
            }
            library.available = catalog.order(&self.available_skills)?;
            for role in self.roles.values_mut() {
                role.skills = catalog.order(&role.skills)?;
            }
            library.catalog = catalog;
        }
        let workspace = match self.workspace.take() {
            Some(files) => Some(files.snapshot(root).await?),
            None => None,
        };
        Ok(Resources {
            extensions: vec![],
            config: self,
            library,
            workspace,
        })
    }
}

impl Resources {
    async fn assemble(
        self,
        kernel: &mut Kernel,
        key: String,
        worker_key: String,
        journal: Option<Journal>,
    ) -> Result<Option<x_kernel::Generation>> {
        let config = self.config;
        anyhow::ensure!(
            journal.is_some() || !config.policy.shared(),
            "shared budget requires a per-team journal, use mount_with_journal"
        );
        let profile_key = serde_json::to_string(&(&config.model, &config.worker))?;
        let mut models = Models::default();
        if let Some(worker) = config.worker {
            models.insert("worker", Client::new(worker, worker_key)?)?;
        }
        models.insert("root", Client::new(config.model, key)?)?;
        let plugin = Loop {
            instructions: config.instructions,
            profile_key,
            policy: config.policy,
            library: self.library,
            journal,
            options: config.options,
            max_calls: config.max_calls,
            delegate: config.delegate,
            team: config.team,
            roles: Arc::new(config.roles),
            limits: config.limits,
        };
        let mut plugins: Vec<Box<dyn Plugin>> =
            vec![Box::new(Tools(config.allow)), Box::new(models)];
        plugins.extend(
            config
                .servers
                .into_iter()
                .map(|s| Box::new(s) as Box<dyn Plugin>),
        );
        if let Some(workspace) = self.workspace {
            plugins.push(Box::new(workspace));
        }
        plugins.push(Box::new(plugin));
        for create in self.extensions {
            plugins.push(create()?);
        }
        kernel.replace(plugins).await
    }
}
struct Loop {
    journal: Option<Journal>,
    profile_key: String,
    library: Library,
    policy: Policy,
    instructions: String,
    options: Options,
    max_calls: usize,
    delegate: bool,
    team: bool,
    roles: Arc<BTreeMap<String, RoleConfig>>,
    limits: Limits,
}
#[async_trait]
impl Plugin for Loop {
    fn manifest(&self) -> Manifest {
        Manifest::new("model-loop")
            .requires::<Models>()
            .requires::<Registry>()
            .provides::<Runtime>()
            .provides::<DriverHooks>()
            .provides::<Arc<Event<StreamEvent>>>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let stream = Arc::new(Event::default());
        ctx.provide(stream.clone())?;
        let models = ctx.require::<Models>()?;
        ctx.provide(DriverHooks::default())?;
        let driver = ModelDriver {
            hooks: ctx.scope().service::<DriverHooks>()?,
            journal: self.journal.clone(),
            library: self.library.clone(),
            profile_key: self.profile_key.clone(),
            policy: self.policy.clone(),
            model: models.get("root")?,
            worker: models
                .get("worker")
                .ok()
                .map(|w| w as Arc<dyn x_model::Model>),
            stream,
            tools: ctx.require::<Registry>()?,
            instructions: self.instructions.clone(),
            options: self.options.clone(),
            max_calls: self.max_calls,
            delegate: self.delegate,
            team: self.team,
            roles: self.roles.clone(),
            max_depth: self.limits.depth,
        };
        Runtime {
            driver: Arc::new(driver),
            limits: self.limits,
        }
        .install(ctx)
        .await
    }
}
