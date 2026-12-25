use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    pub(crate) fn validate(&self) -> Result<()> {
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
    pub steps: u64,
}
impl Snapshot {
    pub fn new(task: impl Into<String>) -> Self {
        let root = Agent {
            id: 1,
            parent: None,
            depth: 0,
            task: task.into(),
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
                ensure!(
                    parent < id
                        && self
                            .agents
                            .get(&parent)
                            .is_some_and(|p| p.depth.checked_add(1) == Some(a.depth)),
                    "invalid parent"
                );
            } else {
                ensure!(id == 1 && a.depth == 0, "invalid root");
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
    fn deliver(&mut self, id: Id, msg: Message, l: Limits) -> Result<()> {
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
            Control::Cancel(_) => {
                let mut ids = vec![id];
                for a in self.agents.values() {
                    if a.parent.is_some_and(|p| ids.contains(&p)) {
                        ids.push(a.id);
                    }
                }
                for i in ids {
                    if !self.agents[&i].status.terminal() {
                        self.settle(i, Status::Cancelled);
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn commit(&mut self, id: Id, count: usize, action: Action, l: Limits) -> Result<()> {
        let a = self.get(id);
        a.history.extend(a.inbox.drain(..count));
        a.turns += 1;
        let steered = !a.inbox.is_empty();
        let depth = a.depth;
        match action {
            Action::Finish(s) if !steered && !self.live_children(id) => {
                self.settle(id, Status::Done(s))
            }
            Action::Wait if !steered => self.get(id).status = Status::Waiting,
            Action::Join | Action::Finish(_) if !steered && self.live_children(id) => {
                self.get(id).status = Status::Joining
            }
            Action::Send(to, text) => self.deliver(to, Message::Peer(id, text), l)?,
            Action::Fork(children) => {
                ensure!(
                    !children.is_empty()
                        && depth < l.depth
                        && children.len() <= l.agents - self.agents.len(),
                    "fork exceeds limits or is empty"
                );
                for child in children {
                    let cid = self.agents.len() as Id + 1;
                    let history = if child.inherit {
                        self.agents[&id].history.clone()
                    } else {
                        vec![]
                    };
                    self.agents.insert(
                        cid,
                        Agent {
                            id: cid,
                            parent: Some(id),
                            depth: depth + 1,
                            task: child.task,
                            history,
                            status: Status::Ready,
                            paused: false,
                            turns: 0,
                            inbox: vec![],
                        },
                    );
                }
                if !steered {
                    self.get(id).status = Status::Joining;
                }
            }
            _ => self.get(id).status = Status::Ready,
        }
        Ok(())
    }
}
