//! Bounded, message-driven teams. One scheduler owns all state transitions.
//!
//! # Wait for a child on a single execution slot
//!
//! The parent returns [Action::Fork] instead of blocking its own driver future.
//! The same slot can run the child and later deliver its final answer.
//!
//! ```
//! use anyhow::Result;
//! use std::sync::Arc;
//! use x_agent::{Action, Agent, Child, Driver, Limits, Memory, Message, Runtime, Snapshot, Status};
//! use x_kernel::async_trait;
//!
//! struct Worker;
//!
//! #[async_trait]
//! impl Driver for Worker {
//!     async fn step(&self, agent: Agent) -> Result<Action> {
//!         if agent.parent.is_some() {
//!             return Ok(Action::Finish("ready".into()));
//!         }
//!         if let Some(Message::Child(_, Status::Done(answer))) = agent.inbox.first() {
//!             return Ok(Action::Finish(answer.clone()));
//!         }
//!         Ok(Action::Fork(vec![Child { task: "check".into(), inherit: false }]))
//!     }
//! }
//!
//! # #[tokio::main]
//! # async fn main() -> Result<()> {
//! let host = Runtime {
//!     driver: Arc::new(Worker),
//!     limits: Limits { parallel: 1, ..Limits::default() },
//! };
//! let (team, handle) = host.team(Snapshot::new("verify"))?;
//! drop(handle);
//! let result = team.run(&Memory).await?;
//! assert_eq!(result.agents[&1].status, Status::Done("ready".into()));
//! assert_eq!(result.steps, 3);
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]
mod observe;
pub use observe::Decision;
mod resources;
mod routing;
mod scheduler;
mod state;
mod store;

use anyhow::Result;
use async_trait::async_trait;
pub use routing::{AgentInfo, Assignment, TeamEvent, valid_role};
pub use scheduler::{Handle, Team};
pub use state::{Action, Agent, Child, Control, Id, Limits, Message, Snapshot, Status};
use std::sync::Arc;
pub use store::{Checkpoint, JsonFile, Memory};
use x_kernel::{Context, Manifest, Plugin};

/// The supplied snapshot contains only the current agent. New messages stay
/// queued until its next step. A step can be retried after a crash.
#[async_trait]
pub trait Driver: Send + Sync + 'static {
    /// Propose one action from the dispatched inbox prefix. Return an error to fail the member and cancel descendants.
    async fn step(&self, agent: Agent) -> Result<Action>;

    /// Register listeners and background work with the agent lifetime.
    /// The scope is reused between turns, and rebuilt after a restart.
    async fn step_scoped(&self, agent: Agent, _owner: &x_kernel::Scope) -> Result<Action> {
        self.step(agent).await
    }
}

/// Reusable driver and bounds for creating independent teams.
#[derive(Clone)]
pub struct Runtime {
    /// Driver shared by all members. Keep per-team resources scoped to each execution.
    pub driver: Arc<dyn Driver>,
    /// Bounds checked at team construction and enforced by the scheduler.
    pub limits: Limits,
}

#[async_trait]
impl Plugin for Runtime {
    fn manifest(&self) -> Manifest {
        Manifest::new("team").provides::<Runtime>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        self.limits.validate()?;
        ctx.provide(self.clone())
    }
}
