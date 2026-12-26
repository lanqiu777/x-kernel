//! Assembly boundary for the reusable kernel, tools, models and team scheduler.
#![forbid(unsafe_code)]
mod driver;
mod journal;
mod library;
mod session;
pub use journal::{Durable, Journal, Step};
pub use library::Library;
pub use session::Policy;
mod team;
use anyhow::{Result, ensure};
use async_trait::async_trait;
pub use driver::{ModelDriver, StreamEvent};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::{path::PathBuf, sync::Arc};
use x_agent::{Limits, Runtime};
use x_kernel::{Context, Event, Kernel, Manifest, Plugin};
use x_model::{Client, Models, Options, Profile, Request};
use x_tools::{Registry, ServerConfig, Skills, Tools};

#[derive(Clone, Default, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct RoleConfig {
    pub instructions: String,
    pub allow: Vec<String>,
    pub skills: Vec<String>,
    pub team: bool,
    pub delegate: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub model: Profile,
    pub worker: Option<Profile>,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub servers: Vec<ServerConfig>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub skills: Vec<String>,
    pub skill_root: Option<PathBuf>,
    #[serde(default)]
    pub available_skills: Vec<String>,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default = "rounds")]
    pub max_calls: usize,
    #[serde(default)]
    pub delegate: bool,
    #[serde(default)]
    pub team: bool,
    #[serde(default)]
    pub roles: BTreeMap<String, RoleConfig>,
}
fn rounds() -> usize {
    8
}

impl Config {
    pub async fn mount(
        self,
        kernel: &mut Kernel,
        key: String,
    ) -> Result<Option<x_kernel::Generation>> {
        self.mount_with_journal(kernel, key, None).await
    }
    pub async fn mount_with_journal(
        mut self,
        kernel: &mut Kernel,
        key: String,
        journal: Option<Journal>,
    ) -> Result<Option<x_kernel::Generation>> {
        self.policy.validate()?;
        let profile_key = serde_json::to_string(&(&self.model, &self.worker))?;
        ensure!(
            (1..=64).contains(&self.max_calls),
            "max_calls outside 1..64"
        );
        ensure!(
            self.roles.keys().all(|name| x_agent::valid_role(name)),
            "invalid or reserved worker role"
        );
        let mut models = Models::default();
        let preflight = |profile: &Profile| -> Result<()> {
            profile.compile(&Request {
                options: self.options.clone(),
                ..Default::default()
            })?;
            ensure!(
                profile.tools
                    || (!self.team
                        && !self.delegate
                        && self.allow.is_empty()
                        && self.available_skills.is_empty()),
                "tool use is disabled on {}",
                profile.model
            );
            Ok(())
        };
        preflight(&self.model)?;
        if let Some(worker) = self.worker {
            preflight(&worker)?;
            let key = std::env::var("X_KERNEL_WORKER_KEY").unwrap_or_default();
            models.insert("worker", Client::new(worker, key)?)?;
        }
        models.insert("root", Client::new(self.model, key)?)?;
        let mut library = Library::default();
        if !self.skills.is_empty()
            || !self.available_skills.is_empty()
            || self.roles.values().any(|r| !r.skills.is_empty())
        {
            let catalog = Skills::discover(
                &self
                    .skill_root
                    .ok_or_else(|| anyhow::anyhow!("missing skill_root"))?,
            )
            .await?;
            for name in catalog.order(&self.skills)? {
                library.shared.push('\n');
                library.shared.push_str(&catalog.load(&name).await?);
            }
            library.available = catalog.order(&self.available_skills)?;
            for role in self.roles.values_mut() {
                ensure!(
                    role.skills.iter().all(|n| library.available.contains(n)),
                    "role requests unavailable skill"
                );
                role.skills = catalog.order(&role.skills)?;
            }
            library.catalog = catalog;
        }
        let plugin = Loop {
            instructions: self.instructions,
            profile_key,
            policy: self.policy,
            library,
            journal,
            options: self.options,
            max_calls: self.max_calls,
            delegate: self.delegate,
            team: self.team,
            roles: Arc::new(self.roles),
            limits: self.limits,
        };
        let mut plugins: Vec<Box<dyn Plugin>> = vec![Box::new(Tools(self.allow)), Box::new(models)];
        plugins.extend(
            self.servers
                .into_iter()
                .map(|s| Box::new(s) as Box<dyn Plugin>),
        );
        plugins.push(Box::new(plugin));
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
            .provides::<Arc<Event<StreamEvent>>>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let stream = Arc::new(Event::default());
        ctx.provide(stream.clone())?;
        let models = ctx.require::<Models>()?;
        let driver = ModelDriver {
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
