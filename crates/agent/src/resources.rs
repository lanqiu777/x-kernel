//! Runtime resources never enter a checkpoint. Each active agent gets a fresh
//! owner on restore. Message routing does not imply ownership of a peer.
use crate::{Id, Snapshot};
use anyhow::Result;
use std::collections::BTreeMap;
use x_kernel::Scope;

#[derive(Default)]
pub(crate) struct Resources {
    root: Scope,
    agents: BTreeMap<Id, Scope>,
}

impl Resources {
    pub fn for_agent(&mut self, id: Id) -> Result<Scope> {
        if let Some(scope) = self.agents.get(&id) {
            return Ok(scope.clone());
        }
        let scope = self.root.fork()?;
        self.agents.insert(id, scope.clone());
        Ok(scope)
    }

    pub async fn retire(&mut self, state: &Snapshot) -> Result<()> {
        let retired: Vec<_> = self
            .agents
            .keys()
            .copied()
            .filter(|id| state.agents[id].status.terminal())
            .collect();
        for id in retired.into_iter().rev() {
            if let Some(scope) = self.agents.remove(&id) {
                scope.close().await?;
            }
        }
        Ok(())
    }

    pub async fn close(&self) -> Result<()> {
        self.root.close().await
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        if !self.root.is_closed()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let root = self.root.clone();
            runtime.spawn(async move {
                let _ = root.close().await;
            });
        }
    }
}
