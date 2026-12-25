use anyhow::Result;
use async_trait::async_trait;
use std::sync::Arc;
use tokio::sync::{Barrier, Notify};
use x_agent::*;

struct Family(bool);
#[async_trait]
impl Driver for Family {
    async fn step(&self, a: Agent) -> Result<Action> {
        if a.depth == 0 && a.turns == 0 {
            return Ok(Action::Fork(
                ["A", "B"]
                    .map(|s| Child {
                        task: s.into(),
                        inherit: self.0,
                    })
                    .into(),
            ));
        }
        if a.depth == 0 {
            return Ok(Action::Finish(format!("{} replies", a.inbox.len())));
        }
        Ok(Action::Finish(a.task))
    }
}
fn runtime(driver: impl Driver) -> Runtime {
    Runtime {
        driver: Arc::new(driver),
        limits: Limits {
            parallel: 1,
            ..Default::default()
        },
    }
}
#[tokio::test]
async fn join_releases_slot_and_preserves_child_order() -> Result<()> {
    let (team, _) = runtime(Family(true)).team(Snapshot::new("root"))?;
    let s = team.run(&Memory).await?;
    assert!(s.complete());
    assert_eq!(s.steps, 4);
    assert_eq!(s.agents[&1].status, Status::Done("2 replies".into()));
    assert_eq!(s.agents[&2].task, "A");
    Ok(())
}
struct Live(Arc<Barrier>, Arc<Notify>);
#[async_trait]
impl Driver for Live {
    async fn step(&self, a: Agent) -> Result<Action> {
        if a.turns == 0 {
            self.0.wait().await;
            self.1.notified().await;
            return Ok(Action::Finish("too early".into()));
        }
        Ok(Action::Finish(format!("{:?}", a.inbox)))
    }
}
#[tokio::test]
async fn steering_during_completion_survives_restart() -> Result<()> {
    let barrier = Arc::new(Barrier::new(2));
    let done = Arc::new(Notify::new());
    let rt = runtime(Live(barrier.clone(), done.clone()));
    let (team, handle) = rt.team(Snapshot::new("root"))?;
    let path = std::env::temp_dir().join(format!("x-kernel-{}.json", std::process::id()));
    let file = JsonFile(path.clone());
    let worker = tokio::spawn(async move { team.run(&file).await });
    barrier.wait().await;
    handle.send(Control::Pause(1)).await?;
    handle.send(Control::User(1, "new".into())).await?;
    done.notify_one();
    drop(handle);
    assert!(!worker.await??.complete());
    let snap = JsonFile(path.clone()).load().await?;
    tokio::fs::remove_file(path).await?;
    let (team, handle) = rt.team(snap)?;
    let worker = tokio::spawn(async move { team.run(&Memory).await });
    handle.send(Control::Resume(1)).await?;
    let s = worker.await??;
    assert_eq!(s.agents[&1].history, [Message::User("new".into())]);
    Ok(())
}
#[tokio::test]
async fn cancel_interrupts_active_driver() -> Result<()> {
    let barrier = Arc::new(Barrier::new(2));
    let rt = runtime(Live(barrier.clone(), Arc::new(Notify::new())));
    let (team, handle) = rt.team(Snapshot::new("root"))?;
    let worker = tokio::spawn(async move { team.run(&Memory).await });
    barrier.wait().await;
    handle.send(Control::Cancel(1)).await?;
    assert_eq!(worker.await??.agents[&1].status, Status::Cancelled);
    Ok(())
}
#[tokio::test]
async fn invalid_fork_does_not_partially_create_children() -> Result<()> {
    let mut rt = runtime(Family(false));
    rt.limits.agents = 2;
    let (team, _) = rt.team(Snapshot::new("root"))?;
    let s = team.run(&Memory).await?;
    assert_eq!(s.agents.len(), 1);
    assert!(matches!(s.agents[&1].status, Status::Failed(_)));
    Ok(())
}

struct Parallel(Barrier);
#[async_trait]
impl Driver for Parallel {
    async fn step(&self, a: Agent) -> Result<Action> {
        if a.depth == 1 {
            self.0.wait().await;
        }
        Family(false).step(a).await
    }
}
#[tokio::test]
async fn siblings_make_concurrent_progress() -> Result<()> {
    let mut rt = runtime(Parallel(Barrier::new(2)));
    rt.limits.parallel = 2;
    rt.limits.timeout_ms = 1000;
    let (team, _) = rt.team(Snapshot::new("root"))?;
    let s = team.run(&Memory).await?;
    assert!(
        s.agents
            .values()
            .all(|a| matches!(a.status, Status::Done(_)))
    );
    Ok(())
}

struct Chat;
#[async_trait]
impl Driver for Chat {
    async fn step(&self, a: Agent) -> Result<Action> {
        match (a.id, a.turns) {
            (2, 0) => Ok(Action::Wait),
            (2, _) => {
                assert_eq!(a.inbox, [Message::Peer(3, "ping".into())]);
                Ok(Action::Finish("pong".into()))
            }
            (3, 0) => Ok(Action::Send(2, "ping".into())),
            _ => Family(false).step(a).await,
        }
    }
}
#[tokio::test]
async fn message_wakes_waiter_without_an_extra_slot() -> Result<()> {
    let (team, _) = runtime(Chat).team(Snapshot::new("root"))?;
    let s = team.run(&Memory).await?;
    assert!(s.complete());
    assert_eq!(s.agents[&2].status, Status::Done("pong".into()));
    Ok(())
}

#[tokio::test]
async fn global_budget_settles_every_agent() -> Result<()> {
    let mut rt = runtime(Family(false));
    rt.limits.steps = 1;
    let (team, _) = rt.team(Snapshot::new("root"))?;
    let s = team.run(&Memory).await?;
    assert!(s.complete());
    assert_eq!(s.steps, 1);
    assert!(
        s.agents
            .values()
            .all(|a| matches!(a.status, Status::Failed(_)))
    );
    Ok(())
}

#[test]
fn reject_inconsistent_snapshots() {
    let mut state = Snapshot::new("bad");
    state.agents.get_mut(&1).unwrap().parent = Some(1);
    assert!(runtime(Chat).team(state).is_err());
}

struct Scoped(Arc<std::sync::atomic::AtomicUsize>);
#[async_trait]
impl Driver for Scoped {
    async fn step(&self, _: Agent) -> Result<Action> {
        unreachable!()
    }
    async fn step_scoped(&self, agent: Agent, scope: &x_kernel::Scope) -> Result<Action> {
        let count = self.0.clone();
        if agent.turns == 0 {
            scope.defer(move || async move {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })?;
        } else {
            assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
        }
        Family(false).step(agent).await
    }
}

#[tokio::test]
async fn resources_live_until_agent_completion() -> Result<()> {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (team, _) = runtime(Scoped(count.clone())).team(Snapshot::new("test"))?;
    assert!(team.run(&Memory).await?.complete());
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 3);
    Ok(())
}
