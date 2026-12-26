use crate::{Assignment, TeamEvent, valid_role};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Id = u64;
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub parallel: usize,
    pub agents: usize,
    pub depth: u32,
    pub steps: u64,
    pub inbox: usize,
    pub timeout_ms: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            parallel: 4,
            agents: 32,
            depth: 5,
            steps: 128,
            inbox: 256,
            timeout_ms: 60000,
        }
    }
}
impl Limits {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.parallel > 0
                && self.agents > 0
                && self.steps > 0
                && self.timeout_ms > 0
                && self.inbox >= self.agents,
            "invalid limits (inbox must fit child completions)"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Message {
    User(String),
    Peer(Id, String),
    Child(Id, Status),
    Team(TeamEvent),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Status {
    Ready,
    Waiting,
    Joining,
    Done(String),
    Failed(String),
    Cancelled,
}
impl Status {
    pub fn terminal(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Failed(_) | Self::Cancelled)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    pub id: Id,
    pub parent: Option<Id>,
    pub depth: u32,
    pub task: String,
    #[serde(default)]
    pub role: String,
    /// Driver-owned state, published only at the same boundary as its action.
    #[serde(default)]
    pub memory: serde_json::Value,
    pub status: Status,
    pub inbox: Vec<Message>,
    pub history: Vec<Message>,
    pub paused: bool,
    pub turns: u64,
}

#[derive(Debug)]
pub struct Child {
    pub task: String,
    pub inherit: bool,
}
#[derive(Debug)]
pub enum Action {
    Finish(String),
    Wait,
    Continue,
    Fork(Vec<Child>),
    Join,
    Send(Id, String),
    Spawn(Vec<Assignment>),
    List,
    Inspect(Id),
    Cancel(Id),
    Record(serde_json::Value, Box<Action>),
}
#[derive(Debug)]
pub enum Control {
    User(Id, String),
    Pause(Id),
    Resume(Id),
    Cancel(Id),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub agents: BTreeMap<Id, Agent>,
    /// Persisted reservations. Values are the inbox prefix visible at launch.
    /// The remainder is steering for the next turn, even after a restart.
    #[serde(default)]
    pub in_flight: BTreeMap<Id, usize>,
    pub steps: u64,
}
impl Snapshot {
    pub fn new(task: impl Into<String>) -> Self {
        let root = Agent {
            id: 1,
            parent: None,
            depth: 0,
            task: task.into(),
            role: "root".into(),
            memory: Default::default(),
            inbox: vec![],
            history: vec![],
            status: Status::Ready,
            paused: false,
            turns: 0,
        };
        Self {
            version: 1,
            agents: BTreeMap::from([(1, root)]),
            steps: 0,
            in_flight: BTreeMap::new(),
        }
    }
    pub fn complete(&self) -> bool {
        self.agents.values().all(|a| a.status.terminal())
    }
    pub(crate) fn validate(&self, l: Limits) -> Result<()> {
        l.validate()?;
        ensure!(
            self.version == 1
                && self.agents.contains_key(&1)
                && self.agents.len() <= l.agents
                && self.steps <= l.steps,
            "invalid checkpoint or limits"
        );
        let used = self
            .agents
            .values()
            .try_fold(self.in_flight.len() as u64, |total, a| {
                total.checked_add(a.turns)
            });
        ensure!(
            used.is_some_and(|n| n <= self.steps),
            "missing step reservation"
        );
        for (id, count) in &self.in_flight {
            ensure!(
                self.agents
                    .get(id)
                    .is_some_and(|a| a.status == Status::Ready && *count <= a.inbox.len()),
                "invalid in-flight mailbox prefix"
            );
        }
        for (i, (&id, a)) in self.agents.iter().enumerate() {
            ensure!(
                id == i as Id + 1 && id == a.id && a.depth <= l.depth,
                "invalid agent identity"
            );
            ensure!(
                a.turns <= self.steps && a.inbox.len() <= l.inbox.saturating_add(l.agents),
                "invalid counters or mailbox"
            );
            ensure!(
                a.status != Status::Joining || self.live_children(id),
                "join with no live child"
            );
            if let Some(parent) = a.parent {
                ensure!(valid_role(&a.role), "invalid worker role");
                ensure!(
                    parent < id
                        && self
                            .agents
                            .get(&parent)
                            .is_some_and(|p| p.depth.checked_add(1) == Some(a.depth)
                                && (p.parent.is_none() || p.role == a.role)),
                    "invalid parent"
                );
            } else {
                ensure!(id == 1 && a.depth == 0 && a.role == "root", "invalid root");
            }
        }
        Ok(())
    }

    fn get(&mut self, id: Id) -> &mut Agent {
        self.agents.get_mut(&id).expect("validated id")
    }

    fn live_children(&self, id: Id) -> bool {
        self.agents
            .values()
            .any(|a| a.parent == Some(id) && !a.status.terminal())
    }
    pub(super) fn deliver(&mut self, id: Id, msg: Message, l: Limits) -> Result<()> {
        let a = self
            .agents
            .get_mut(&id)
            .ok_or_else(|| anyhow::anyhow!("unknown recipient"))?;
        ensure!(!a.status.terminal(), "recipient is closed");
        ensure!(a.inbox.len() < l.inbox, "mailbox full");
        a.inbox.push(msg);
        a.status = Status::Ready;
        Ok(())
    }

    pub(crate) fn settle(&mut self, id: Id, status: Status) {
        self.in_flight.remove(&id);
        self.get(id).status = status.clone();
        if let Some(p) = self.agents[&id].parent {
            let joined = !self.live_children(p);
            let parent = self.get(p);
            if !parent.status.terminal() {
                // Completion messages have a reserved slot per child.
                parent.inbox.push(Message::Child(id, status));
                if parent.status != Status::Joining || joined {
                    parent.status = Status::Ready;
                }
            }
        }
    }

    /// A failed supervisor can no longer receive results or wake waiters.
    /// Terminate its branch in parent-first order without notifying dead owners.
    pub(super) fn end_subtree(&mut self, id: Id, outcome: Status) {
        let mut branch = BTreeSet::from([id]);
        for a in self.agents.values() {
            if a.parent.is_some_and(|p| branch.contains(&p)) {
                branch.insert(a.id);
            }
        }
        self.settle(id, outcome);
        for child in branch.into_iter().skip(1) {
            if !self.agents[&child].status.terminal() {
                self.settle(child, Status::Cancelled);
            }
        }
    }

    pub(crate) fn control(&mut self, c: Control, l: Limits) -> Result<()> {
        let id = match c {
            Control::User(id, _)
            | Control::Pause(id)
            | Control::Resume(id)
            | Control::Cancel(id) => id,
        };
        ensure!(
            self.agents.get(&id).is_some_and(|a| !a.status.terminal()),
            "unknown or terminal agent"
        );
        match c {
            Control::User(_, s) => self.deliver(id, Message::User(s), l)?,
            Control::Pause(_) => self.get(id).paused = true,
            Control::Resume(_) => self.get(id).paused = false,
            Control::Cancel(_) => self.end_subtree(id, Status::Cancelled),
        }
        Ok(())
    }

    pub(crate) fn commit(&mut self, id: Id, count: usize, action: Action, l: Limits) -> Result<()> {
        ensure!(
            self.in_flight.remove(&id) == Some(count),
            "missing step reservation"
        );
        let (memory, action) = match action {
            Action::Record(memory, action) => (Some(memory), *action),
            action => (None, action),
        };
        ensure!(
            !matches!(action, Action::Record(..)),
            "nested records are not supported"
        );
        let a = self.get(id);
        a.history.extend(a.inbox.drain(..count));
        a.turns += 1;
        let steered = !a.inbox.is_empty();
        let reply = match action {
            Action::Finish(s) if !steered && !self.live_children(id) => {
                self.settle(id, Status::Done(s));
                None
            }
            Action::Wait if !steered => {
                self.get(id).status = Status::Waiting;
                None
            }
            Action::Join | Action::Finish(_) if !steered && self.live_children(id) => {
                self.get(id).status = Status::Joining;
                None
            }
            Action::Join if !steered => Some(Ok(TeamEvent::Joined)),
            Action::Send(to, text) => Some(self.send(id, to, text, l)),
            Action::List => Some(self.inspect(id, None)),
            Action::Inspect(target) => Some(self.inspect(id, Some(target))),
            Action::Cancel(target) => Some(self.cancel_child(id, target, l)),
            Action::Spawn(tasks) => {
                let children = tasks.into_iter().map(|t| (t, false)).collect();
                Some(
                    self.create_children(id, children, l)
                        .map(TeamEvent::Spawned),
                )
            }
            Action::Fork(children) => {
                let parent = &self.agents[&id];
                let role = if parent.parent.is_none() {
                    "worker"
                } else {
                    &parent.role
                };
                let children = children
                    .into_iter()
                    .map(|c| {
                        (
                            Assignment {
                                task: c.task,
                                role: role.to_owned(),
                            },
                            c.inherit,
                        )
                    })
                    .collect();
                self.create_children(id, children, l)?;
                if !steered {
                    self.get(id).status = Status::Joining;
                }
                None
            }
            _ => {
                self.get(id).status = Status::Ready;
                None
            }
        };
        let agent = self.get(id);
        if let Some(reply) = reply {
            let event = reply.unwrap_or_else(|e| TeamEvent::Rejected(e.to_string()));
            // One scheduler receipt per step, independent of external inbox quota.
            agent.inbox.push(Message::Team(event));
            agent.status = Status::Ready;
        }
        if let Some(memory) = memory {
            agent.memory = memory;
        }
        Ok(())
    }
}
