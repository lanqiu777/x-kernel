//! Team operations are resolved by the scheduler. Drivers neither reserve ids
//! nor access another agent's input, private state or full result.
use crate::{Agent, Id, Limits, Message, Snapshot, Status};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// One requested child of [crate::Action::Spawn]. New children start with empty history.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    /// Nonblank task text of at most 65,536 UTF-8 bytes.
    pub task: String,
    /// Worker role, defaulting to `worker`. Only the root may choose a different role.
    #[serde(default = "worker")]
    pub role: String,
}

fn worker() -> String {
    "worker".into()
}

/// Accept nonempty ASCII worker names of up to 64 letters, digits, underscores or hyphens, reserving `root`.
pub fn valid_role(role: &str) -> bool {
    role != "root"
        && !role.is_empty()
        && role.len() <= 64
        && role
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Privacy-preserving member metadata for inspection, without task, messages or private results.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentInfo {
    /// Member identifier within this snapshot.
    pub id: Id,
    /// Direct supervisor, absent for the root.
    pub parent: Option<Id>,
    /// Role chosen at creation.
    pub role: String,
    /// Lifecycle label without answer or failure payload.
    pub status: String,
    /// Whether the scheduler is withholding new dispatches.
    pub paused: bool,
    /// Number of committed steps.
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

/// Scheduler receipt delivered to the requesting member's mailbox.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TeamEvent {
    /// Assigned member IDs in the requested order.
    Spawned(Vec<Id>),
    /// Visible members matching a list or inspection request.
    Agents(Vec<AgentInfo>),
    /// A message was enqueued at this recipient. Reading it can happen later.
    Sent(Id),
    /// The scheduler cancelled this direct child and its live descendants.
    Cancelled(Id),
    /// A join was requested with no remaining live children.
    Joined,
    /// A rejected operation returned to the driver for handling.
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
