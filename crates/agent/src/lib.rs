//! Bounded, message-driven teams. One scheduler owns all state transitions.
#![forbid(unsafe_code)]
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
    async fn step(&self, agent: Agent) -> Result<Action>;

    /// Register listeners and background work with the agent lifetime.
    /// The scope is reused between turns, and rebuilt after a restart.
    async fn step_scoped(&self, agent: Agent, _owner: &x_kernel::Scope) -> Result<Action> {
        self.step(agent).await
    }
}

#[derive(Clone)]
pub struct Runtime {
    pub driver: Arc<dyn Driver>,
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
