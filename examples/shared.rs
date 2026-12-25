use x_kernel::{Context, Event, Kernel, Manifest, Plugin, Result, async_trait};

struct Messages;
#[async_trait]
impl Plugin for Messages {
    fn manifest(&self) -> Manifest {
        Manifest::new("messages").provides::<Event<String>>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.provide(Event::<String>::default())
    }
}
struct Monitor;
#[async_trait]
impl Plugin for Monitor {
    fn manifest(&self) -> Manifest {
        Manifest::new("monitor").requires::<Event<String>>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.require::<Event<String>>()?
            .on(ctx.scope(), |s| println!("monitor: {s}"))
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let mut kernel = Kernel::default();
    kernel
        .replace(vec![Box::new(Monitor), Box::new(Messages)])
        .await?;
    let app = kernel.current().unwrap();
    println!("loaded: {:?}", app.order());
    let bus = app.service::<Event<String>>()?;
    let a = app.fork()?;
    let b = app.fork()?;
    bus.on(&a, |s| println!("A: {s}"))?;
    bus.on(&b, |s| println!("B: {s}"))?;
    a.spawn(|stop| async move {
        stop.cancelled().await;
        println!("A stopped")
    })?;
    bus.emit(&"both active".into());
    a.close().await?;
    bus.emit(&"only B active".into());
    kernel.shutdown().await
}
