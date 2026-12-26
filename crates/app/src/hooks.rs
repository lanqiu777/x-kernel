//! Embedding hooks carry metadata only. A guard may stop the operation but
//! cannot rewrite its role, tool grants, or provider-native history.
use anyhow::Result;
use x_kernel::{Event, Hook};
use x_model::Usage;

#[derive(Debug, Clone)]
pub struct Invocation {
    pub agent: x_agent::Id,
    pub role: String,
    pub turn: u64,
    pub round: usize,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Model,
    Tool(String),
    Team(String),
    Skill,
}

#[derive(Default)]
pub struct DriverHooks {
    /// Run on both replayed and fresh requests, before journal lookup.
    pub before: Hook<Invocation, Result<()>>,
    /// A settled model result consumed by the driver, including cache hits.
    /// Deduplicate on (agent, turn, round) when accounting across restarts.
    pub usage: Event<(Invocation, Usage)>,
}
