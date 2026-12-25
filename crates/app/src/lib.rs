//! Assembly boundary for the reusable kernel, tools, models and team scheduler.
#![forbid(unsafe_code)]
mod driver;
use anyhow::{Result, ensure};
use async_trait::async_trait;
pub use driver::ModelDriver;
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};
use x_agent::{Limits, Runtime};
use x_kernel::{Context, Kernel, Manifest, Plugin};
use x_model::{Client, Options, Profile};
use x_tools::{Registry, ServerConfig, Skills, Tools};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub model: Profile,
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
        let mut plugins: Vec<Box<dyn Plugin>> = vec![
            Box::new(Tools(self.allow)),
            Box::new(Client::new(self.model, key)?),
        ];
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
            .requires::<Client>()
            .requires::<Registry>()
            .provides::<Runtime>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let driver = ModelDriver {
            model: ctx.require::<Client>()?,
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
