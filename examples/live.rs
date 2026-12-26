//! Run with cargo run -p x-kernel --example live
use x_kernel::{Context, LiveHost, Manifest, Plugin, PluginStatus, Result, async_trait};

struct Config(u32);
struct Display;

#[async_trait]
impl Plugin for Config {
    fn manifest(&self) -> Manifest {
        Manifest::new("config").provides::<u32>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.provide(self.0)
    }
}

#[async_trait]
impl Plugin for Display {
    fn manifest(&self) -> Manifest {
        Manifest::new("display")
            .requires::<u32>()
            .provides::<String>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let limit = ctx.require::<u32>()?;
        ctx.provide(format!("worker limit = {limit}"))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut host = LiveHost::default();
    host.install(Box::new(Display)).await?;
    println!("display: {:?}", host.status("display"));
    host.install(Box::new(Config(2))).await?;
    println!("{}", host.service::<String>()?);
    host.replace(Box::new(Config(8))).await?;
    println!("{}", host.service::<String>()?);
    host.disable("config").await?;
    assert!(matches!(
        host.status("display"),
        Some(PluginStatus::Pending { .. })
    ));
    host.enable("config").await?;
    assert_eq!(host.status("display"), Some(PluginStatus::Active));
    host.shutdown().await
}
