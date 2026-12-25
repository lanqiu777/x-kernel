use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use x_kernel::{Context, Event, Kernel, Manifest, Plugin, Result, Scope, async_trait};

type Trace = Arc<Mutex<Vec<String>>>;
struct TestPlugin(Manifest, Trace);

#[async_trait]
impl Plugin for TestPlugin {
    fn manifest(&self) -> Manifest {
        self.0.clone()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let name = self.0.name.clone();
        self.1.lock().unwrap().push(name.clone());
        let trace = self.1.clone();
        ctx.scope().defer(move || async move {
            trace.lock().unwrap().push(format!("-{name}"));
            Ok(())
        })?;
        match self.0.name.as_str() {
            "one" => ctx.provide(1usize),
            "two" => ctx.provide(2usize),
            "client" => ctx.provide(ctx.require::<usize>()?.to_string()),
            "bad" => anyhow::bail!("injected failure"),
            "undeclared" => ctx.provide(false),
            "peek" => ctx.require::<usize>().map(|_| ()),
            _ => Ok(()),
        }
    }
}
fn p(m: Manifest, t: &Trace) -> Box<dyn Plugin> {
    Box::new(TestPlugin(m, t.clone()))
}
fn server(name: &str) -> Manifest {
    Manifest::new(name).provides::<usize>()
}
fn client() -> Manifest {
    Manifest::new("client")
        .requires::<usize>()
        .provides::<String>()
}

#[tokio::test]
async fn dependency_order_and_reverse_shutdown() -> Result<()> {
    let t = Trace::default();
    let mut k = Kernel::default();
    k.replace(vec![p(client(), &t), p(server("one"), &t)])
        .await?;
    assert_eq!(&*k.current().unwrap().service::<String>()?, "1");
    k.shutdown().await?;
    assert_eq!(*t.lock().unwrap(), ["one", "client", "-client", "-one"]);
    Ok(())
}

#[tokio::test]
async fn graph_errors_before_effects() {
    let t = Trace::default();
    let mut k = Kernel::default();
    for (specs, reason) in [
        (vec![client()], "missing service"),
        (vec![client(), server("one").requires::<String>()], "cycle"),
        (vec![server("one"), server("two")], "duplicate service"),
        (vec![server("one"), server("one")], "duplicate plugin"),
    ] {
        let err = k
            .replace(specs.into_iter().map(|m| p(m, &t)).collect())
            .await
            .err()
            .unwrap();
        assert!(err.to_string().contains(reason), "{err}");
    }
    assert!(t.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_replacement_keeps_previous_generation() -> Result<()> {
    let t = Trace::default();
    let mut k = Kernel::default();
    k.replace(vec![p(server("one"), &t)]).await?;
    assert!(
        k.replace(vec![p(server("two"), &t), p(Manifest::new("bad"), &t)])
            .await
            .is_err()
    );
    assert_eq!(*t.lock().unwrap(), ["one", "two", "bad", "-bad", "-two"]);
    assert_eq!(*k.current().unwrap().service::<usize>()?, 1);
    let old = k.replace(vec![p(server("two"), &t)]).await?.unwrap();
    assert_eq!(*old.service::<usize>()?, 1);
    assert_eq!(*k.current().unwrap().service::<usize>()?, 2);
    old.shutdown().await?;
    assert!(old.service::<usize>().is_err());
    k.shutdown().await
}

#[tokio::test]
async fn manifest_is_enforced() {
    let t = Trace::default();
    let mut k = Kernel::default();
    for m in [
        server("empty"),
        Manifest::new("undeclared"),
        Manifest::new("peek"),
    ] {
        assert!(k.replace(vec![p(m, &t)]).await.is_err());
        assert!(k.current().is_none());
    }
}

#[tokio::test]
async fn sibling_subscriptions_are_independent() -> Result<()> {
    let root = Scope::default();
    let a = root.fork()?;
    let b = root.fork()?;
    let bus = Event::<usize>::default();
    let n = Arc::new(AtomicUsize::default());
    for (s, weight) in [(&a, 10), (&b, 1)] {
        let n = n.clone();
        bus.on(s, move |i| {
            n.fetch_add(weight * i, Ordering::SeqCst);
        })?;
    }
    bus.emit(&1);
    a.close().await?;
    bus.emit(&2);
    root.close().await?;
    bus.emit(&5);
    assert_eq!(n.load(Ordering::SeqCst), 13);
    assert!(b.is_closed());
    assert!(b.fork().is_err());
    assert!(bus.on(&b, |_| {}).is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_close_drains_once_and_collects_errors() -> Result<()> {
    let s = Scope::default();
    let t = Trace::default();
    for label in ["first", "second"] {
        let t = t.clone();
        s.defer(move || async move {
            t.lock().unwrap().push(label.into());
            if label == "second" {
                anyhow::bail!("cleanup failed")
            }
            Ok(())
        })?;
    }
    let trace = t.clone();
    s.spawn(move |stop| async move {
        stop.cancelled().await;
        trace.lock().unwrap().push("task".into());
    })?;
    let (a, b) = tokio::join!(s.close(), s.close());
    assert_eq!(a.unwrap_err().to_string(), b.unwrap_err().to_string());
    assert_eq!(*t.lock().unwrap(), ["task", "second", "first"]);
    assert!(s.spawn(|_| async {}).is_err());
    Ok(())
}

#[tokio::test]
async fn timeout_aborts_uncooperative_task() {
    let s = Scope::new(Duration::from_millis(10));
    s.spawn(|_| std::future::pending()).unwrap();
    assert!(s.close().await.unwrap_err().to_string().contains("grace"));
}

#[tokio::test]
async fn cancelled_waiter_does_not_lose_cleanup() -> Result<()> {
    let s = Scope::default();
    let other = s.clone();
    let (start, started) = tokio::sync::oneshot::channel();
    let (finish, done) = tokio::sync::oneshot::channel();
    s.defer(move || async move {
        start.send(()).unwrap();
        done.await?;
        Ok(())
    })?;
    let waiter = tokio::spawn(async move { other.close().await });
    started.await?;
    waiter.abort();
    finish.send(()).unwrap();
    s.close().await
}

#[tokio::test]
async fn ordered_hooks_dispose_together() -> Result<()> {
    use x_kernel::Hook;
    let s = Scope::default();
    let h = Hook::<u32, Option<u32>>::default();
    h.on(&s, |v| Some(v + 1))?;
    h.on(&s, |v| Some(v + 2))?;
    assert_eq!(h.first(&1), Some(2));
    assert_eq!(h.serial(&2), vec![Some(3), Some(4)]);
    assert_eq!(h.parallel(Arc::new(2)).await?, h.serial(&2));
    let transform = Hook::<u32, Result<u32>>::default();
    transform.on(&s, |n| Ok(n + 1))?;
    transform.on(&s, |n| Ok(n * 3))?;
    assert_eq!(transform.transform(1)?, 6);
    s.close().await?;
    assert_eq!(h.first(&1), None);
    assert_eq!(transform.transform(1)?, 1);
    Ok(())
}

#[tokio::test]
async fn profile_rejects_unknown_factory_without_replacing_current() -> Result<()> {
    let mut k = Kernel::default();
    let mut catalog = x_kernel::Catalog::<String>::default();
    catalog.register("service", |name| Ok(p(server(name), &Trace::default())))?;
    catalog
        .mount(&mut k, &[("service".into(), "one".into())])
        .await?;
    assert!(
        catalog
            .mount(&mut k, &[("unknown".into(), "two".into())])
            .await
            .is_err()
    );
    assert_eq!(*k.current().unwrap().service::<usize>()?, 1);
    k.shutdown().await
}
