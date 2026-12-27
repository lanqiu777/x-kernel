use super::*;
use async_trait::async_trait;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use x_agent::{Limits, Memory, Runtime, Snapshot, Status};
use x_model::{Model, Protocol, Reply, Request, Update};

#[derive(Default)]
struct Script(AtomicUsize);

#[async_trait]
impl Model for Script {
    async fn generate(&self, r: &Request, _: &mut (dyn FnMut(Update) + Send)) -> Result<Reply> {
        if r.instructions.contains("reader instructions") {
            assert!(r.tools.is_empty());
            return Ok(Reply::text(Protocol::Chat, "read".into()));
        }
        let n = self.0.fetch_add(1, Ordering::Relaxed);
        let (name, args) = match n {
            0 => (
                "spawn",
                json!({"tasks":[{"task":"read data","role":"reader"}]}),
            ),
            1 => ("list_agents", json!({})),
            2 => ("inspect_agent", json!({"id":2})),
            3 => ("join", json!({})),
            _ => return Ok(Reply::text(Protocol::Chat, "finished".into())),
        };
        assert!(r.tools.iter().any(|t| t.name == name));
        Protocol::Chat.parse(json!({"choices":[{"finish_reason":"tool_calls",
            "message":{"role":"assistant","tool_calls":[{
                "id":format!("call-{n}"),"type":"function",
                "function":{"name":name,"arguments":args.to_string()}
            }]}
        }]}))
    }
}

fn driver() -> ModelDriver {
    let reader = RoleConfig {
        instructions: "reader instructions".into(),
        ..Default::default()
    };
    ModelDriver {
        hooks: Default::default(),
        journal: None,
        profile_key: String::new(),
        library: Default::default(),
        policy: Default::default(),
        model: Arc::new(Script::default()),
        worker: None,
        stream: Default::default(),
        tools: Default::default(),
        instructions: String::new(),
        options: Default::default(),
        max_calls: 8,
        delegate: true,
        team: true,
        roles: Arc::new(BTreeMap::from([("reader".into(), reader)])),
        max_depth: 2,
    }
}

#[tokio::test]
async fn model_dispatch_runs_named_worker_and_rejoins() -> Result<()> {
    let db = crate::Journal::memory()?;
    let mut driver = driver();
    driver.journal = Some(db.clone());
    let rt = Runtime {
        driver: Arc::new(driver),
        limits: Limits {
            parallel: 1,
            ..Default::default()
        },
    };
    let (team, _) = rt.team(Snapshot::new("root"))?;
    let state = team.run(&Memory).await?;
    assert_eq!(state.agents[&1].status, Status::Done("finished".into()));
    assert_eq!(state.agents[&2].role, "reader");
    assert_eq!(state.agents[&2].status, Status::Done("read".into()));
    let spans = db.timeline().await?;
    assert_eq!(
        spans
            .iter()
            .map(|span| span.name.as_str())
            .collect::<Vec<_>>(),
        ["spawn", "list_agents", "inspect_agent", "join"],
    );
    assert!(
        spans
            .iter()
            .all(|span| span.kind == "team" && span.status == "submitted" && span.agent == 1)
    );
    Ok(())
}

fn call(name: &str, args: Value) -> Call {
    Call {
        id: "call".into(),
        name: name.into(),
        args,
    }
}

#[test]
fn permissions_apply_at_advertisement_and_dispatch() -> Result<()> {
    let mut driver = driver();
    let mut agent = Snapshot::new("root").agents.remove(&1).unwrap();
    let spawn = |role: &str| call("spawn", json!({"tasks":[{"task":"read","role":role}]}));
    for invalid in [
        spawn("root"),
        spawn("unknown"),
        call("wait", json!({"id":1})),
        call("inspect_agent", json!({"id":"1"})),
        call("send_message", json!({"id":1,"text":"hello","from":4})),
        call("delegate", json!({"tasks":[]})),
    ] {
        assert!(parse(&driver, &agent, &invalid).is_err());
    }
    driver.team = false;
    assert_eq!(tools(&driver, &agent)?.len(), 1);
    assert!(parse(&driver, &agent, &spawn("reader")).is_err());
    driver.team = true;
    driver.delegate = false;
    assert!(parse(&driver, &agent, &spawn("reader")).is_err());
    driver.delegate = true;
    agent.parent = Some(1);
    agent.depth = 1;
    agent.id = 2;
    agent.role = "reader".into();
    assert!(tools(&driver, &agent)?.is_empty());
    assert!(parse(&driver, &agent, &call("list_agents", json!({}))).is_err());
    let reader = Arc::make_mut(&mut driver.roles).get_mut("reader").unwrap();
    reader.team = true;
    reader.delegate = true;
    assert!(parse(&driver, &agent, &spawn("worker")).is_err());
    assert!(matches!(
        parse(&driver, &agent, &spawn("reader"))?,
        Some(Action::Spawn(_))
    ));
    agent.depth = 2;
    assert!(parse(&driver, &agent, &spawn("reader")).is_err());
    Ok(())
}

#[tokio::test]
async fn guard_can_deny_spawn_without_exposing_the_transcript() -> Result<()> {
    let driver = driver();
    let scope = x_kernel::Scope::default();
    driver.hooks.before.on(&scope, |invocation| {
        anyhow::ensure!(
            invocation.operation != crate::Operation::Team("spawn".into()),
            "blocked"
        );
        Ok(())
    })?;
    let rt = Runtime {
        driver: Arc::new(driver),
        limits: Limits::default(),
    };
    let (team, _) = rt.team(Snapshot::new("private task"))?;
    let state = team.run(&Memory).await?;
    assert_eq!(state.agents.len(), 1);
    assert_eq!(state.agents[&1].status, Status::Failed("blocked".into()));
    scope.close().await?;
    Ok(())
}
