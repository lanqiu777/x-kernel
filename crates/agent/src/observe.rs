//! Scheduler facts captured by the single writer. Exclude prompts, inbox
//! bodies, role names, private errors and application-owned agent memory.
use crate::{Action, AgentInfo, Control, Id, Message, Snapshot, TeamEvent};
use serde::Serialize;

/// A decision persisted with its resulting checkpoint. A dispatch is recorded
/// before its future starts. Every other row describes an accepted transition
/// or a rejection, never merely a request by a driver.
#[derive(Clone, Debug, Serialize)]
pub struct Decision {
    /// Fixed event code, independent of user input.
    pub kind: &'static str,
    /// Source member or the target of a user command.
    pub agent: Id,
    /// Zero-based dispatch index, or next turn for idle controls.
    pub turn: u64,
    /// Recipients of actual deliveries or newly created children.
    pub targets: Vec<Id>,
    /// Agent status after this decision, with private payloads removed.
    pub status: String,
    /// Pending messages at this boundary.
    pub inbox: usize,
    /// Elapsed monotonic driver time including tools and approval waits.
    pub elapsed_ms: Option<u64>,
}

impl Decision {
    pub(crate) fn new(state: &Snapshot, id: Id, kind: &'static str) -> Self {
        let agent = &state.agents[&id];
        Self {
            kind,
            agent: id,
            turn: agent.turns,
            targets: vec![],
            status: AgentInfo::from(agent).status,
            inbox: agent.inbox.len(),
            elapsed_ms: None,
        }
    }

    pub(crate) fn control(c: &Control) -> (Id, &'static str) {
        match c {
            Control::User(id, _) => (*id, "user"),
            Control::Pause(id) => (*id, "pause"),
            Control::Resume(id) => (*id, "resume"),
            Control::Cancel(id) => (*id, "cancel"),
        }
    }

    pub(crate) fn action(a: &Action) -> &'static str {
        match a {
            Action::Record(_, inner) => Self::action(inner),
            Action::Fork(_) => "delegate",
            Action::Spawn(_) => "spawn",
            Action::Wait => "wait",
            Action::Join => "join",
            Action::Finish(_) => "finish",
            Action::Send(..) => "send",
            Action::List => "list",
            Action::Inspect(_) => "inspect",
            Action::Cancel(_) => "cancel_child",
            Action::Continue => "continue",
        }
    }

    pub(crate) fn settled(
        state: &Snapshot,
        id: Id,
        turn: u64,
        prior_count: usize,
        kind: &'static str,
        ms: u64,
    ) -> Self {
        let mut event = Self::new(state, id, kind);
        let agent = &state.agents[&id];
        event.turn = turn;
        event.elapsed_ms = Some(ms);
        if matches!(kind, "spawn" | "delegate") {
            event.targets = ((prior_count as u64 + 1)..=state.agents.len() as u64).collect();
        }
        if matches!(
            kind,
            "spawn" | "send" | "cancel_child" | "inspect" | "list" | "join"
        ) && let Some(Message::Team(receipt)) = agent.inbox.last()
        {
            match receipt {
                TeamEvent::Sent(to) | TeamEvent::Cancelled(to) => event.targets.push(*to),
                TeamEvent::Rejected(_) => event.kind = "rejected",
                _ => {}
            }
        }
        if agent.status.terminal()
            && let Some(parent) = agent.parent
            && !state.agents[&parent].status.terminal()
        {
            event.targets.push(parent);
        }
        event
    }
}
