//! Transactional replacement of the entire plugin graph.
use crate::{Plugin, Registry, Result, Scope, get, install_checked, resolver::resolve};
use anyhow::{Context as _, ensure};
use std::sync::Arc;

/// An immutable set of installed services with its own lifetime.
pub struct Generation {
    services: Registry,
    scope: Scope,
    order: Vec<String>,
}
impl Generation {
    /// Look up a service while this generation is open. A cloned handle
    /// keeps its value alive but cannot prevent scope cancellation.
    pub fn service<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        ensure!(!self.scope.is_closed(), "generation closed");
        get(&self.services)
    }
    /// Create a child with this generation’s service bindings.
    pub fn fork(&self) -> Result<Scope> {
        self.scope.fork_with(self.services.clone())
    }
    /// Inspect plugin names in successful installation order.
    pub fn order(&self) -> &[String] {
        &self.order
    }
    /// Cancel all descendants, then wait for tasks and cleanup to finish.
    pub async fn shutdown(&self) -> Result<()> {
        self.scope.close().await
    }
}

// Schedule rollback if an install future is abandoned or panics.
impl Drop for Generation {
    fn drop(&mut self) {
        if !self.scope.is_closed()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let scope = self.scope.clone();
            let services = std::mem::take(&mut self.services);
            runtime.spawn(async move {
                let _ = scope.close().await;
                drop(services);
            });
        }
    }
}

/// A host that publishes a complete [`Generation`] only after every install succeeds.
#[derive(Default)]
pub struct Kernel {
    current: Option<Generation>,
}
impl Kernel {
    /// Return the published generation, if one is mounted.
    pub fn current(&self) -> Option<&Generation> {
        self.current.as_ref()
    }

    /// Install into a private generation. The caller owns the retired generation
    /// and should shut it down only once existing users have finished.
    pub async fn replace(&mut self, plugins: Vec<Box<dyn Plugin>>) -> Result<Option<Generation>> {
        let specs: Vec<_> = plugins.iter().map(|p| p.manifest()).collect();
        let plan = resolve(&specs, false)?;
        let mut next = Generation {
            services: Registry::new(),
            scope: Scope::default(),
            order: vec![],
        };
        for i in plan {
            let m = &specs[i];
            let scope = next.scope.fork_with(m.inputs(&next.services))?;
            let result = install_checked(plugins[i].as_ref(), m, &mut next.services, scope).await;
            if let Err(e) = result {
                let error = Err(e).with_context(|| format!("install {}", m.name));
                if let Err(cleanup) = next.shutdown().await {
                    return error.context(format!("rollback failed: {cleanup:#}"));
                }
                return error;
            }
            next.order.push(m.name.clone());
        }
        Ok(self.current.replace(next))
    }

    /// Take the published generation out of service and await its shutdown.
    pub async fn shutdown(&mut self) -> Result<()> {
        if let Some(current) = self.current.take() {
            current.shutdown().await?;
        }
        Ok(())
    }
}
