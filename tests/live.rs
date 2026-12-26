use std::sync::{Arc, Mutex};
use tokio::{
    sync::Notify,
    time::{Duration, timeout},
};
use x_kernel::{
    Context, Kernel, LiveHost, Manifest, Plugin, PluginStatus, Result, Scope, async_trait,
};

type Log = Arc<Mutex<Vec<String>>>;

struct Number(u32, Log);
struct Consumer(Log);
struct Optional;
struct Independent;

#[async_trait]
impl Plugin for Number {
    fn manifest(&self) -> Manifest {
        Manifest::new("number").provides::<u32>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let n = self.0;
        let log = self.1.clone();
        ctx.scope().defer(move || async move {
            log.lock().unwrap().push(format!("-number{n}"));
            Ok(())
        })?;
        ctx.provide(n)?;
        assert_eq!(*ctx.scope().service::<u32>()?, n);
        Ok(())
    }
}

#[async_trait]
impl Plugin for Consumer {
    fn manifest(&self) -> Manifest {
        Manifest::new("consumer")
            .requires::<u32>()
            .provides::<String>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let n = *ctx.require::<u32>()?;
        assert_eq!(*ctx.scope().service::<u32>()?, n);
        assert!(ctx.scope().service::<bool>().is_err());
        let log = self.0.clone();
        ctx.scope().defer(move || async move {
            log.lock().unwrap().push(format!("-consumer{n}"));
            Ok(())
        })?;
        anyhow::ensure!(n != 0, "refuse zero");
        ctx.provide(n.to_string())
    }
}

#[async_trait]
impl Plugin for Optional {
    fn manifest(&self) -> Manifest {
        Manifest::new("optional")
            .optional::<String>()
            .provides::<usize>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        assert!(ctx.optional::<bool>().is_err());
        ctx.provide(ctx.optional::<String>()?.map_or(0, |s| s.len()))
    }
}

#[async_trait]
impl Plugin for Independent {
    fn manifest(&self) -> Manifest {
        Manifest::new("other").provides::<bool>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.provide(true)
    }
}

#[tokio::test]
async fn dependency_changes_are_incremental_and_reversible() -> Result<()> {
    let log = Log::default();
    let mut h = LiveHost::default();
    h.install(Box::new(Independent)).await?;
    let unchanged = h.service::<bool>()?;
    h.install(Box::new(Optional)).await?;
    h.install(Box::new(Consumer(log.clone()))).await?;
    assert_eq!(
        h.status("consumer"),
        Some(PluginStatus::Pending {
            missing: vec!["u32"]
        })
    );
    assert_eq!(*h.service::<usize>()?, 0);
    h.install(Box::new(Number(10, log.clone()))).await?;
    assert_eq!(h.order(), ["other", "number", "consumer", "optional"]);
    assert_eq!(*h.service::<usize>()?, 2);
    let old = h.service::<String>()?;
    h.replace(Box::new(Number(1, log.clone()))).await?;
    assert_eq!(old.as_str(), "10");
    assert_eq!(*h.service::<usize>()?, 1);
    assert_eq!(*log.lock().unwrap(), ["-consumer10", "-number10"]);
    h.disable("number").await?;
    assert_eq!(h.status("number"), Some(PluginStatus::Disabled));
    assert!(h.service::<String>().is_err());
    assert_eq!(*h.service::<usize>()?, 0);
    h.enable("number").await?;
    assert_eq!(h.status("consumer"), Some(PluginStatus::Active));
    h.uninstall("number").await?;
    assert_eq!(h.status("number"), None);
    assert!(h.service::<String>().is_err());
    assert!(h.enable("number").await.is_err());
    h.install(Box::new(Number(7, log.clone()))).await?;
    assert_eq!(*h.service::<String>()?, "7");
    assert!(Arc::ptr_eq(&unchanged, &h.service::<bool>()?));
    h.shutdown().await?;
    h.shutdown().await?;
    assert!(h.order().is_empty());
    assert!(h.service::<usize>().is_err());
    Ok(())
}

#[tokio::test]
async fn failed_consumer_rolls_back_provider_and_preserves_unmodified_graph() -> Result<()> {
    let mut h = LiveHost::default();
    let log = Log::default();
    h.install(Box::new(Number(1, log.clone()))).await?;
    h.install(Box::new(Consumer(log.clone()))).await?;
    let original = h.service::<String>()?;
    let e = h
        .replace(Box::new(Number(0, log.clone())))
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("refuse zero"));
    assert!(Arc::ptr_eq(&original, &h.service::<String>()?));
    assert_eq!(*h.service::<u32>()?, 1);
    assert_eq!(*log.lock().unwrap(), ["-consumer0", "-number0"]);
    h.shutdown().await?;
    Ok(())
}

struct Cycle;
#[async_trait]
impl Plugin for Cycle {
    fn manifest(&self) -> Manifest {
        Manifest::new("cycle")
            .provides::<u32>()
            .requires::<String>()
    }
    async fn install(&self, _: &mut Context<'_>) -> Result<()> {
        unreachable!("preflight failed")
    }
}

#[tokio::test]
async fn reject_cycles_even_if_one_plugin_was_pending() -> Result<()> {
    let mut h = LiveHost::default();
    h.install(Box::new(Consumer(Log::default()))).await?;
    assert!(
        h.install(Box::new(Cycle))
            .await
            .unwrap_err()
            .to_string()
            .contains("cycle")
    );
    assert!(h.status("cycle").is_none());
    h.install(Box::new(Number(1, Log::default()))).await?;
    assert!(
        h.install(Box::new(Cycle))
            .await
            .unwrap_err()
            .to_string()
            .contains("duplicate service")
    );
    h.shutdown().await
}

struct Stalled(Arc<Notify>, Arc<Notify>);
#[async_trait]
impl Plugin for Stalled {
    fn manifest(&self) -> Manifest {
        Manifest::new("stalled")
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let done = self.1.clone();
        ctx.scope().defer(move || async move {
            done.notify_one();
            Ok(())
        })?;
        self.0.notify_one();
        std::future::pending().await
    }
}
#[tokio::test]
async fn cancelling_an_install_cleans_its_unpublished_resources() -> Result<()> {
    let mut h = LiveHost::default();
    h.install(Box::new(Independent)).await?;
    let ready = Arc::new(Notify::new());
    let closed = Arc::new(Notify::new());
    tokio::select! {
        _=h.install(Box::new(Stalled(ready.clone(),closed.clone())))=>panic!("unexpected completion"),
        _=ready.notified()=>{}
    }
    timeout(Duration::from_secs(2), closed.notified()).await?;
    assert_eq!(h.order(), ["other"]);
    assert_eq!(h.status("stalled"), None);
    h.shutdown().await
}

#[tokio::test]
async fn generation_forks_inherit_and_override_without_affecting_siblings() -> Result<()> {
    let mut k = Kernel::default();
    k.replace(vec![Box::new(Number(1, Log::default()))]).await?;
    let g = k.current().unwrap();
    let a = g.fork()?;
    let b = g.fork()?;
    let nested = a.fork()?;
    assert!(Arc::ptr_eq(&a.service::<u32>()?, &g.service::<u32>()?));
    a.provide(2u32)?;
    assert!(a.provide(3u32).is_err());
    assert_eq!(*nested.service::<u32>()?, 2);
    assert_eq!(*b.service::<u32>()?, 1);
    a.close().await?;
    assert!(nested.service::<u32>().is_err());
    assert!(nested.provide(true).is_err());
    assert_eq!(*b.service::<u32>()?, 1);
    k.shutdown().await?;
    assert!(b.service::<u32>().is_err());
    Ok(())
}

#[tokio::test]
async fn scoped_events_route_up_only_and_callbacks_can_reenter() -> Result<()> {
    let root = Scope::default();
    let a = root.fork()?;
    let b = root.fork()?;
    let log = Log::default();
    for (name, s) in [("root", &root), ("a", &a), ("b", &b)] {
        let target = log.clone();
        s.on::<u32>(move |value| target.lock().unwrap().push(format!("{name}{value}")))?;
    }
    let echo = a.clone();
    a.on::<bool>(move |_| echo.emit(&2u32).unwrap())?;
    root.emit(&1u32)?;
    a.emit(&true)?;
    a.close().await?;
    assert!(a.emit(&3u32).is_err());
    b.emit(&4u32)?;
    assert_eq!(
        *log.lock().unwrap(),
        ["root1", "a2", "root2", "b4", "root4"]
    );
    root.close().await
}

struct BrokenCleanup;
#[async_trait]
impl Plugin for BrokenCleanup {
    fn manifest(&self) -> Manifest {
        Manifest::new("broken")
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.scope()
            .defer(|| async { anyhow::bail!("resource busy") })
    }
}

#[tokio::test]
async fn cleanup_error_after_commit_is_reported_without_reviving_old_state() -> Result<()> {
    let mut h = LiveHost::default();
    h.install(Box::new(BrokenCleanup)).await?;
    let error = h.uninstall("broken").await.unwrap_err();
    assert!(error.is::<x_kernel::CommittedCleanupError>());
    let error = error.to_string();
    assert!(error.contains("committed"));
    assert!(error.contains("resource busy"));
    assert_eq!(h.status("broken"), None);
    h.shutdown().await
}
