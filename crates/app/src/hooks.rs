//! Embedding hooks carry metadata only. A guard may stop the operation but
//! cannot rewrite its role, tool grants, or provider-native history.
use anyhow::Result;
use x_kernel::{Event, Hook};
use x_model::Usage;

/// Public coordinates supplied to policy guards and usage listeners.
#[derive(Debug, Clone)]
pub struct Invocation {
    /// Unique member within the current team.
    pub agent: x_agent::Id,
    /// Effective role at dispatch.
    pub role: String,
    /// Zero-based committed step count for the member.
    pub turn: u64,
    /// Zero-based generation number within this step.
    pub round: usize,
    /// Effect about to be attempted or replayed.
    pub operation: Operation,
}

/// Effect class exposed without prompts, arguments or result bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// Generate a model reply.
    Model,
    /// Invoke the named registry tool.
    Tool(String),
    /// Submit the named action to the scheduler.
    Team(String),
    /// Load an authorized skill or reference.
    Skill,
}

/// Scoped extension points exposed as a service on the active generation.
#[derive(Default)]
pub struct DriverHooks {
    /// Run on both replayed and fresh requests, before journal lookup.
    pub before: Hook<Invocation, Result<()>>,
    /// A settled model result consumed by the driver, including cache hits.
    /// Deduplicate on (agent, turn, round) when accounting across restarts.
    pub usage: Event<(Invocation, Usage)>,
}
