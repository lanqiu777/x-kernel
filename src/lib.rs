//! Small Tokio plugin kernel. See examples/shared.rs for a complete application.
#![forbid(unsafe_code)]

mod catalog;
mod event;
mod scope;
pub use anyhow::Result;
use anyhow::{Context as _, anyhow, bail, ensure};
pub use async_trait::async_trait;
pub use catalog::Catalog;
pub use event::{Event, Hook};
pub use scope::Scope;
use std::{
    any::{Any, TypeId, type_name},
    collections::{HashMap, HashSet},
    sync::Arc,
};

type Registry = HashMap<TypeId, Arc<dyn Any + Send + Sync>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    id: TypeId,
    name: &'static str,
}
impl Key {
    fn of<T: 'static>() -> Self {
        Self {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub name: String,
    requires: Vec<Key>,
    provides: Vec<Key>,
}
impl Manifest {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            requires: vec![],
            provides: vec![],
        }
    }
    pub fn requires<T: Send + Sync + 'static>(mut self) -> Self {
        self.requires.push(Key::of::<T>());
        self
    }
    pub fn provides<T: Send + Sync + 'static>(mut self) -> Self {
        self.provides.push(Key::of::<T>());
        self
    }
}

#[async_trait]
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> Manifest;
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()>;
}

fn get<T: Send + Sync + 'static>(registry: &Registry) -> Result<Arc<T>> {
    registry
        .get(&TypeId::of::<T>())
        .cloned()
        .and_then(|v| v.downcast().ok())
        .ok_or_else(|| anyhow!("unavailable service {}", type_name::<T>()))
}

/// Exists only while installing one plugin. Long-lived work captures handles,
/// never a mutable reference to the registry.
pub struct Context<'a> {
    manifest: &'a Manifest,
    services: &'a mut Registry,
    scope: Scope,
}
impl Context<'_> {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn provide<T: Send + Sync + 'static>(&mut self, value: T) -> Result<()> {
        let key = Key::of::<T>();
        ensure!(
            self.manifest.provides.contains(&key),
            "undeclared export {}",
            key.name
        );
        ensure!(
            !self.services.contains_key(&key.id),
            "duplicate export {}",
            key.name
        );
        self.services.insert(key.id, Arc::new(value));
        Ok(())
    }
    pub fn require<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        let key = Key::of::<T>();
        ensure!(
            self.manifest.requires.contains(&key),
            "undeclared dependency {}",
            key.name
        );
        get(self.services)
    }
}

/// An immutable set of installed services with its own lifetime.
pub struct Generation {
    services: Registry,
    scope: Scope,
    order: Vec<String>,
}
impl Generation {
    pub fn service<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        ensure!(!self.scope.is_closed(), "generation closed");
        get(&self.services)
    }
    pub fn fork(&self) -> Result<Scope> {
        self.scope.fork()
    }
    pub fn order(&self) -> &[String] {
        &self.order
    }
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

#[derive(Default)]
pub struct Kernel {
    current: Option<Generation>,
}
impl Kernel {
    pub fn current(&self) -> Option<&Generation> {
        self.current.as_ref()
    }

    /// Install into a private generation. The caller owns the retired generation
    /// and should shut it down only once existing users have finished.
    pub async fn replace(&mut self, plugins: Vec<Box<dyn Plugin>>) -> Result<Option<Generation>> {
        let specs: Vec<_> = plugins.iter().map(|p| p.manifest()).collect();
        let plan = resolve(&specs)?;
        let mut next = Generation {
            services: Registry::new(),
            scope: Scope::default(),
            order: vec![],
        };
        for i in plan {
            let m = &specs[i];
            let mut ctx = Context {
                manifest: m,
                services: &mut next.services,
                scope: next.scope.fork()?,
            };
            let result = plugins[i].install(&mut ctx).await.and_then(|_| {
                ensure!(!ctx.scope.is_closed(), "plugin closed its own scope");
                for key in &m.provides {
                    ensure!(
                        ctx.services.contains_key(&key.id),
                        "missing export {}",
                        key.name
                    );
                }
                Ok(())
            });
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

    pub async fn shutdown(&mut self) -> Result<()> {
        if let Some(current) = self.current.take() {
            current.shutdown().await?;
        }
        Ok(())
    }
}

/// Stable topological sort with complete preflight before side effects.
fn resolve(specs: &[Manifest]) -> Result<Vec<usize>> {
    let mut names = HashSet::new();
    let mut providers = HashMap::new();
    for m in specs {
        ensure!(!m.name.trim().is_empty(), "empty plugin name");
        ensure!(names.insert(&m.name), "duplicate plugin {}", m.name);
        for key in &m.provides {
            if let Some(other) = providers.insert(key, &m.name) {
                bail!(
                    "duplicate service {} from {} and {}",
                    key.name,
                    other,
                    m.name
                );
            }
        }
    }
    for m in specs {
        for key in &m.requires {
            ensure!(
                providers.contains_key(key),
                "{} requires missing service {}",
                m.name,
                key.name
            );
        }
    }
    let mut ready = HashSet::new();
    let mut pending: Vec<usize> = (0..specs.len()).collect();
    let mut order = vec![];
    while !pending.is_empty() {
        let Some(pos) = pending
            .iter()
            .position(|&i| specs[i].requires.iter().all(|k| ready.contains(k)))
        else {
            bail!(
                "dependency cycle blocks {:?}",
                pending.iter().map(|&i| &specs[i].name).collect::<Vec<_>>()
            )
        };
        let i = pending.remove(pos);
        ready.extend(specs[i].provides.iter().copied());
        order.push(i);
    }
    Ok(order)
}
