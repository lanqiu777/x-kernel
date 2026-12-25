//! Assembly boundary for the reusable kernel, tools, models and team scheduler.
#![forbid(unsafe_code)]
mod driver;
use anyhow::{Result, ensure};
use async_trait::async_trait;
pub use driver::{ModelDriver, StreamEvent};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};
use x_agent::{Limits, Runtime};
use x_kernel::{Context, Event, Kernel, Manifest, Plugin};
use x_model::{Client, Models, Options, Profile, Request};
use x_tools::{Registry, ServerConfig, Skills, Tools};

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
    #[serde(default = "rounds")]
    pub max_calls: usize,
    #[serde(default)]
    pub delegate: bool,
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
        ensure!(
            (1..=64).contains(&self.max_calls),
            "max_calls outside 1..64"
        );
        let mut models = Models::default();
        let preflight = |profile: &Profile| -> Result<()> {
            profile.compile(&Request {
                options: self.options.clone(),
                ..Default::default()
            })?;
            ensure!(
                profile.tools || (!self.delegate && self.allow.is_empty()),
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
        let mut instructions = self.instructions;
        if !self.skills.is_empty() {
            let skills = Skills::discover(
                &self
                    .skill_root
                    .ok_or_else(|| anyhow::anyhow!("missing skill_root"))?,
            )
            .await?;
            for name in self.skills {
                instructions.push('\n');
                instructions.push_str(&skills.load(&name).await?);
            }
        }
        let plugin = Loop {
            instructions,
            options: self.options,
            max_calls: self.max_calls,
            delegate: self.delegate,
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
    instructions: String,
    options: Options,
    max_calls: usize,
    delegate: bool,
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
