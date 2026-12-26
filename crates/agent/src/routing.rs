//! Team operations are resolved by the scheduler. Drivers neither reserve ids
//! nor access another agent's input, private state or full result.
use crate::{Agent, Id, Limits, Message, Snapshot, Status};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub task: String,
    #[serde(default = "worker")]
    pub role: String,
}

fn worker() -> String {
    "worker".into()
}

pub fn valid_role(role: &str) -> bool {
    role != "root"
        && !role.is_empty()
        && role.len() <= 64
        && role
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentInfo {
    pub id: Id,
    pub parent: Option<Id>,
    pub role: String,
    pub status: String,
    pub paused: bool,
    pub turns: u64,
}

impl From<&Agent> for AgentInfo {
    fn from(agent: &Agent) -> Self {
        // Never serialize Status itself here. Done and Failed carry private data.
        let label = match agent.status {
            Status::Ready => "ready",
            Status::Waiting => "waiting",
            Status::Joining => "joining",
            Status::Done(_) => "done",
            Status::Failed(_) => "failed",
            Status::Cancelled => "cancelled",
        };
        Self {
            id: agent.id,
            parent: agent.parent,
            role: agent.role.clone(),
            status: label.into(),
            paused: agent.paused,
            turns: agent.turns,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TeamEvent {
    Spawned(Vec<Id>),
    Agents(Vec<AgentInfo>),
    Sent(Id),
    Cancelled(Id),
    Joined,
    Rejected(String),
}

impl Snapshot {
    fn visible(&self, from: Id, other: &Agent) -> bool {
        let parent = self.agents[&from].parent;
        from == other.id
            || other.parent == Some(from)
            || parent == Some(other.id)
            || parent == other.parent
    }

    pub(super) fn inspect(&self, from: Id, target: Option<Id>) -> Result<TeamEvent> {
        let summaries: Vec<_> = self
            .agents
            .values()
            .filter(|a| target.is_none_or(|id| a.id == id) && self.visible(from, a))
            .map(AgentInfo::from)
            .collect();
        ensure!(!summaries.is_empty(), "unknown or inaccessible agent");
        Ok(TeamEvent::Agents(summaries))
    }

    pub(super) fn send(&mut self, from: Id, to: Id, text: String, l: Limits) -> Result<TeamEvent> {
        ensure!(
            from != to && self.agents.get(&to).is_some_and(|a| self.visible(from, a)),
            "unknown or inaccessible recipient"
        );
        ensure!(
            !text.trim().is_empty() && text.len() <= 65536,
            "message must be 1..65536 bytes"
        );
        self.deliver(to, Message::Peer(from, text), l)?;
        Ok(TeamEvent::Sent(to))
    }

    pub(super) fn cancel_child(&mut self, from: Id, target: Id, l: Limits) -> Result<TeamEvent> {
        ensure!(
            self.agents
                .get(&target)
                .is_some_and(|a| a.parent == Some(from)),
            "can only cancel direct children"
        );
        self.control(crate::Control::Cancel(target), l)?;
        Ok(TeamEvent::Cancelled(target))
    }

    pub(super) fn create_children(
        &mut self,
        from: Id,
        children: Vec<(Assignment, bool)>,
        l: Limits,
    ) -> Result<Vec<Id>> {
        let parent = &self.agents[&from];
        let depth = parent.depth;
        ensure!(
            !children.is_empty()
                && depth < l.depth
                && children.len() <= l.agents - self.agents.len(),
            "fork exceeds limits or is empty"
        );
        for (assignment, _) in &children {
            ensure!(
                !assignment.task.trim().is_empty() && assignment.task.len() <= 65536,
                "invalid child task"
            );
            ensure!(
                valid_role(&assignment.role)
                    && (parent.parent.is_none() || assignment.role == parent.role),
                "invalid child role"
            );
        }
        // All fallible validation precedes insertion, so a failed batch never
        // leaves partially initialized children or gaps in the id sequence.
        let mut ids = Vec::with_capacity(children.len());
        for (assignment, inherit) in children {
            let id = self.agents.len() as Id + 1;
            let history = if inherit {
                self.agents[&from].history.clone()
            } else {
                vec![]
            };
            self.agents.insert(
                id,
                Agent {
                    id,
                    parent: Some(from),
                    depth: depth + 1,
                    task: assignment.task,
                    role: assignment.role,
                    history,
                    status: Status::Ready,
                    paused: false,
                    turns: 0,
                    inbox: vec![],
                    memory: Default::default(),
                },
            );
            ids.push(id);
        }
        Ok(ids)
    }
}
