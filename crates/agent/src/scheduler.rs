use crate::resources::Resources;
use crate::{Checkpoint, Control, Id, Runtime, Snapshot, Status};
use anyhow::{Result, anyhow};
use std::{collections::HashMap, time::Duration};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

type Command = (Control, oneshot::Sender<Result<()>>);

#[derive(Clone)]
pub struct Handle {
    tx: mpsc::Sender<Command>,
    updates: watch::Receiver<Snapshot>,
}
impl Handle {
    pub async fn send(&self, control: Control) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send((control, tx))
            .await
            .map_err(|_| anyhow!("run closed"))?;
        rx.await?
    }
    pub fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.updates.clone()
    }
}

pub struct Team {
    runtime: Runtime,
    state: Snapshot,
    rx: mpsc::Receiver<Command>,
    updates: watch::Sender<Snapshot>,
}
impl Runtime {
    pub fn team(&self, mut state: Snapshot) -> Result<(Team, Handle)> {
        // Legacy v1 snapshots predate explicit roles.
        for a in state.agents.values_mut() {
            if a.role.is_empty() {
                a.role = if a.parent.is_none() { "root" } else { "worker" }.into();
            }
        }
        state.validate(self.limits)?;
        let (tx, rx) = mpsc::channel(64);
        let (updates, watch) = watch::channel(state.clone());
        Ok((
            Team {
                runtime: self.clone(),
                state,
                rx,
                updates,
            },
            Handle { tx, updates: watch },
        ))
    }
}

impl Team {
    /// Initial state before execution. Use Handle::subscribe for live updates.
    pub fn snapshot(&self) -> &Snapshot {
        &self.state
    }

    /// The scheduler is the single writer. Never await a driver while holding
    /// a concurrency slot needed by its children. Dropping run aborts all jobs.
    pub async fn run(self, store: &dyn Checkpoint) -> Result<Snapshot> {
        let mut resources = Resources::default();
        let outcome = self.drive(store, &mut resources).await;
        let cleanup = resources.close().await;
        match (outcome, cleanup) {
            (Ok(state), Ok(())) => Ok(state),
            (Err(e), Err(c)) => Err(e.context(format!("team teardown failed: {c:#}"))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }
    async fn drive(
        mut self,
        store: &dyn Checkpoint,
        resources: &mut Resources,
    ) -> Result<Snapshot> {
        let l = self.runtime.limits;
        let mut jobs = JoinSet::new();
        let mut active: HashMap<Id, CancellationToken> = HashMap::new();
        let mut open = true;
        let mut ack: Option<(oneshot::Sender<Result<()>>, Result<()>)> = None;
        loop {
            // Both control commands and model actions can cancel subtrees.
            for (id, token) in &active {
                if self.state.agents[id].status.terminal() {
                    token.cancel();
                }
            }
            let mut launch = vec![];
            let mut ready: Vec<_> = self
                .state
                .agents
                .values()
                .filter(|a| !a.paused && a.status == Status::Ready && !active.contains_key(&a.id))
                .map(|a| (!self.state.in_flight.contains_key(&a.id), a.turns, a.id))
                .collect();
            ready.sort_unstable();
            for (_, _, id) in ready.into_iter().take(l.parallel - active.len()) {
                if self.state.agents[&id].status.terminal() {
                    continue;
                }
                let mut agent = self.state.agents[&id].clone();
                if let Some(&prefix) = self.state.in_flight.get(&id) {
                    // A previous process saved this dispatch before committing it.
                    // Replay the original input without charging the step twice.
                    agent.inbox.truncate(prefix);
                } else {
                    if self.state.steps >= l.steps {
                        self.state
                            .end_subtree(id, Status::Failed("step budget exhausted".into()));
                        continue;
                    }
                    self.state.steps += 1;
                    self.state.in_flight.insert(id, agent.inbox.len());
                }
                launch.push(agent);
            }
            store.save(&self.state).await?;
            resources.retire(&self.state).await?;
            self.updates.send_replace(self.state.clone());
            if let Some((tx, result)) = ack.take() {
                let _ = tx.send(result);
            }
            for agent in launch {
                if self.state.agents[&agent.id].status.terminal() {
                    continue;
                }
                let driver = self.runtime.driver.clone();
                let token = CancellationToken::new();
                let id = agent.id;
                let scope = resources.for_agent(id)?;
                active.insert(id, token.clone());
                jobs.spawn(async move {
                    let n = agent.inbox.len();
                    let out = tokio::select! {
                        biased;
                        _ = token.cancelled() => Err(anyhow!("cancelled")),
                        v = tokio::time::timeout(Duration::from_millis(l.timeout_ms), driver.step_scoped(agent, &scope)) =>
                            v.unwrap_or_else(|_|Err(anyhow!("step timed out"))),
                    };
                    (id, n, out)
                });
            }
            if jobs.is_empty() {
                if self.state.complete() {
                    break;
                }
                if self
                    .state
                    .agents
                    .values()
                    .any(|a| a.status == Status::Ready && !a.paused)
                {
                    continue;
                }
                if !open {
                    break;
                }
            }
            tokio::select! {
                biased;
                msg = self.rx.recv(), if open => {
                    if let Some((command, tx)) = msg {
                        let result = self.state.control(command, l);
                        ack = Some((tx, result));
                    } else { open = false; }
                }
                Some(job) = jobs.join_next(), if !jobs.is_empty() => {
                    let (id, n, out) = job?;
                    active.remove(&id);
                    if self.state.agents[&id].status.terminal() { continue; }
                    if let Err(e) = out.and_then(|action| self.state.commit(id, n, action, l)) {
                        self.state.end_subtree(id, Status::Failed(format!("{e:#}")));
                    }
                }
            }
        }
        Ok(self.state)
    }
}
