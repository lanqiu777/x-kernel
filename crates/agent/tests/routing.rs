use anyhow::Result;
use async_trait::async_trait;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{sync::Notify, time::timeout};
use x_agent::*;

fn runtime(driver: impl Driver, parallel: usize) -> Runtime {
    Runtime {
        driver: Arc::new(driver),
        limits: Limits {
            parallel,
            ..Default::default()
        },
    }
}
fn assignment(role: &str) -> Assignment {
    Assignment {
        task: "child task".into(),
        role: role.into(),
    }
}

struct Exchange;
#[async_trait]
impl Driver for Exchange {
    async fn step(&self, a: Agent) -> Result<Action> {
        use Message::{Child, Peer, Team};
        use TeamEvent::*;
        Ok(match (a.id, a.turns) {
            (1, 0) => Action::Record(
                json!({"secret":"marker"}),
                Box::new(Action::Spawn(vec![assignment("editor")])),
            ),
            (2, 0) => {
                assert_eq!(a.role, "editor");
                assert!(a.memory.is_null());
                Action::Record(json!("private"), Box::new(Action::Wait))
            }
            (1, 1) => {
                assert_eq!(a.memory, json!({"secret":"marker"}));
                assert_eq!(a.inbox, vec![Team(Spawned(vec![2]))]);
                Action::Inspect(2)
            }
            (1, 2) => {
                let [Team(Agents(rows))] = a.inbox.as_slice() else {
                    panic!("missing inspect receipt")
                };
                assert_eq!(rows[0].status, "waiting");
                let text = serde_json::to_string(rows)?;
                assert!(!text.contains("private") && !text.contains("child task"));
                Action::Send(2, "go".into())
            }
            (2, 1) => {
                assert_eq!(a.inbox, vec![Peer(1, "go".into())]);
                assert_eq!(a.memory, json!("private"));
                Action::Finish("complete".into())
            }
            (1, 3) => {
                assert_eq!(
                    a.inbox,
                    vec![Team(Sent(2)), Child(2, Status::Done("complete".into()))]
                );
                Action::Join
            }
            (1, 4) => {
                assert_eq!(a.inbox, vec![Team(Joined)]);
                Action::Finish("ok".into())
            }
            _ => panic!("unexpected step"),
        })
    }
}

#[tokio::test]
async fn typed_receipts_and_private_memory_survive_legacy_migration() -> Result<()> {
    let mut state = serde_json::to_value(Snapshot::new("root"))?;
    let root = state["agents"]["1"].as_object_mut().unwrap();
    root.remove("role");
    root.remove("memory");
    let (team, _) = runtime(Exchange, 1).team(serde_json::from_value(state)?)?;
    let state = team.run(&Memory).await?;
    assert!(state.complete());
    assert_eq!(state.agents[&1].role, "root");
    assert_eq!(state.agents[&1].status, Status::Done("ok".into()));
    Ok(())
}

struct AbortChild(Notify);
#[async_trait]
impl Driver for AbortChild {
    async fn step(&self, a: Agent) -> Result<Action> {
        Ok(match (a.id, a.turns) {
            (1, 0) => Action::Spawn(vec![assignment("worker")]),
            (1, 1) => {
                self.0.notified().await;
                Action::Cancel(2)
            }
            (2, 0) => {
                self.0.notify_one();
                std::future::pending().await
            }
            (1, 2) => {
                assert!(a.inbox.contains(&Message::Team(TeamEvent::Cancelled(2))));
                Action::Finish("ok".into())
            }
            _ => panic!("unexpected step"),
        })
    }
}

#[tokio::test]
async fn model_cancellation_interrupts_active_child() -> Result<()> {
    let (team, _) = runtime(AbortChild(Notify::new()), 2).team(Snapshot::new("root"))?;
    let state = timeout(Duration::from_secs(2), team.run(&Memory)).await??;
    assert_eq!(state.agents[&2].status, Status::Cancelled);
    assert!(state.complete());
    Ok(())
}

struct WaitRace(Arc<Notify>, Arc<Notify>);
#[async_trait]
impl Driver for WaitRace {
    async fn step(&self, a: Agent) -> Result<Action> {
        if a.turns == 0 {
            self.0.notify_one();
            self.1.notified().await;
            return Ok(Action::Wait);
        }
        assert_eq!(a.inbox, vec![Message::User("wake up".into())]);
        Ok(Action::Finish("received".into()))
    }
}

#[tokio::test]
async fn wait_does_not_lose_steering_during_generation() -> Result<()> {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (team, handle) =
        runtime(WaitRace(entered.clone(), release.clone()), 1).team(Snapshot::new("root"))?;
    let task = tokio::spawn(async move { team.run(&Memory).await });
    entered.notified().await;
    handle.send(Control::Pause(1)).await?;
    handle.send(Control::User(1, "wake up".into())).await?;
    release.notify_one();
    let mut updates = handle.subscribe();
    timeout(
        Duration::from_secs(2),
        updates.wait_for(|s| s.agents[&1].turns == 1),
    )
    .await??;
    assert!(updates.borrow().agents[&1].paused);
    handle.send(Control::Resume(1)).await?;
    drop(handle);
    let state = task.await??;
    assert_eq!(state.agents[&1].status, Status::Done("received".into()));
    Ok(())
}

struct Restricted;
#[async_trait]
impl Driver for Restricted {
    async fn step(&self, a: Agent) -> Result<Action> {
        if a.parent.is_none() {
            return Ok(match a.turns {
                0 => Action::Spawn(vec![assignment("writer"), assignment("root")]),
                1 => {
                    assert!(matches!(
                        a.inbox.as_slice(),
                        [Message::Team(TeamEvent::Rejected(_))]
                    ));
                    Action::Spawn(vec![assignment("editor"), assignment("writer")])
                }
                _ => Action::Finish("ok".into()),
            });
        }
        if a.turns > 0 {
            assert!(matches!(
                a.inbox.as_slice(),
                [Message::Team(TeamEvent::Rejected(_))]
            ));
        }
        Ok(match a.turns {
            0 => Action::Spawn(vec![assignment("worker")]),
            1 => Action::Cancel(if a.id == 2 { 3 } else { 2 }),
            2 => Action::Cancel(1),
            _ => Action::Finish("denied".into()),
        })
    }
}
#[tokio::test]
async fn spawn_is_atomic_and_workers_cannot_change_role_or_cancel_peers() -> Result<()> {
    let (team, _) = runtime(Restricted, 1).team(Snapshot::new("root"))?;
    let state = team.run(&Memory).await?;
    assert!(state.complete());
    assert_eq!(state.agents.len(), 3);
    for id in [2, 3] {
        assert_eq!(state.agents[&id].status, Status::Done("denied".into()));
    }
    Ok(())
}

struct Replay;
#[async_trait]
impl Driver for Replay {
    async fn step(&self, a: Agent) -> Result<Action> {
        if a.turns == 0 {
            assert_eq!(a.inbox, vec![Message::User("initial".into())]);
            return Ok(Action::Record(
                json!("replayed"),
                Box::new(Action::Finish("early".into())),
            ));
        }
        assert_eq!(a.inbox, vec![Message::User("later".into())]);
        assert_eq!(a.history, vec![Message::User("initial".into())]);
        assert_eq!(a.memory, json!("replayed"));
        Ok(Action::Finish("ok".into()))
    }
}

#[tokio::test]
async fn crash_replays_original_mailbox_prefix_and_preserves_step_budget() -> Result<()> {
    let entered = Arc::new(Notify::new());
    let mut snapshot = Snapshot::new("root");
    snapshot
        .agents
        .get_mut(&1)
        .unwrap()
        .inbox
        .push(Message::User("initial".into()));
    let (team, handle) =
        runtime(WaitRace(entered.clone(), Arc::new(Notify::new())), 1).team(snapshot)?;
    let task = tokio::spawn(async move { team.run(&Memory).await });
    entered.notified().await;
    handle.send(Control::User(1, "later".into())).await?;
    let persisted = serde_json::to_vec(&*handle.subscribe().borrow())?;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let mut rt = runtime(Replay, 1);
    rt.limits.steps = 2;
    let checkpoint: Snapshot = serde_json::from_slice(&persisted)?;
    assert_eq!(checkpoint.in_flight.get(&1), Some(&1));
    let mut invalid = checkpoint.clone();
    invalid.in_flight.insert(1, 3);
    assert!(rt.team(invalid).is_err());
    let (team, _) = rt.team(checkpoint)?;
    let state = team.run(&Memory).await?;
    assert_eq!(state.steps, 2);
    assert!(state.in_flight.is_empty());
    assert_eq!(state.agents[&1].status, Status::Done("ok".into()));
    Ok(())
}

struct FailingOwner;
#[async_trait]
impl Driver for FailingOwner {
    async fn step(&self, a: Agent) -> Result<Action> {
        match (a.id, a.turns) {
            (1, 0) => Ok(Action::Spawn(vec![assignment("reader")])),
            (2, 0) => Ok(Action::Wait),
            (1, 1) => anyhow::bail!("supervisor failed"),
            _ => panic!("unexpected dispatch"),
        }
    }
}

#[tokio::test]
async fn owner_failure_releases_waiting_children_even_with_open_controls() -> Result<()> {
    let (team, handle) = runtime(FailingOwner, 1).team(Snapshot::new("root"))?;
    let state = timeout(Duration::from_secs(2), team.run(&Memory)).await??;
    assert!(state.complete());
    assert!(matches!(state.agents[&1].status, Status::Failed(_)));
    assert_eq!(state.agents[&2].status, Status::Cancelled);
    assert!(state.in_flight.is_empty());
    drop(handle);
    Ok(())
}
