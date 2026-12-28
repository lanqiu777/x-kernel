//! Compose typed services and scope their lifetimes to a Tokio host.
//!
//! Choose [`Kernel`] for whole-graph updates or [`LiveHost`] for incremental
//! updates. Each [`Plugin`] declares its dependencies in a [`Manifest`]. During
//! installation, use [`Context`] for services and its [`Scope`] to own tasks,
//! subscriptions and cleanup. Explicit shutdown waits for cleanup to finish.
//!
//! # Install a service and use it from a child scope
//!
//! ```
//! use x_kernel::{Context, Kernel, Manifest, Plugin, Result, async_trait};
//!
//! struct Config;
//! struct Limit(usize);
//!
//! #[async_trait]
//! impl Plugin for Config {
//!     fn manifest(&self) -> Manifest {
//!         Manifest::new("config").provides::<Limit>()
//!     }
//!
//!     async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
//!         ctx.provide(Limit(8))
//!     }
//! }
//!
//! # #[tokio::main]
//! # async fn main() -> Result<()> {
//! let mut kernel = Kernel::default();
//! kernel.replace(vec![Box::new(Config)]).await?;
//! let generation = kernel.current().unwrap();
//! let request = generation.fork()?;
//! request.provide(Limit(2))?;
//! assert_eq!(request.service::<Limit>()?.0, 2);
//! assert_eq!(generation.service::<Limit>()?.0, 8);
//! kernel.shutdown().await?;
//! assert!(request.is_closed());
//! # Ok(())
//! # }
//! ```
#![deny(missing_docs)]
#![forbid(unsafe_code)]

mod catalog;
mod event;
mod generation;
mod live;
mod resolver;
mod scope;
pub use anyhow::Result;
use anyhow::{anyhow, ensure};
pub use async_trait::async_trait;
pub use catalog::Catalog;
pub use event::{Event, Hook};
pub use generation::{Generation, Kernel};
pub use live::{CommittedCleanupError, LiveHost, PluginStatus};
pub use scope::Scope;
use std::{
    any::{Any, TypeId, type_name},
    collections::HashMap,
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

/// Installation contract. Each service type must have a single provider.
/// Use distinct wrapper types or a named registry for multiple instances.
#[derive(Clone, Debug)]
pub struct Manifest {
    /// Stable, unique plugin identifier within a host.
    pub name: String,
    requires: Vec<Key>,
    optional: Vec<Key>,
    provides: Vec<Key>,
}
impl Manifest {
    /// Begin a declaration with no inputs or exports.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            requires: vec![],
            optional: vec![],
            provides: vec![],
        }
    }
    /// Require an export before this plugin can activate.
    pub fn requires<T: Send + Sync + 'static>(mut self) -> Self {
        self.requires.push(Key::of::<T>());
        self
    }
    /// When present, optional services participate in dependency ordering.
    pub fn optional<T: Send + Sync + 'static>(mut self) -> Self {
        self.optional.push(Key::of::<T>());
        self
    }

    fn inputs(&self, registry: &Registry) -> Registry {
        self.requires
            .iter()
            .chain(&self.optional)
            .filter_map(|k| registry.get(&k.id).map(|v| (k.id, v.clone())))
            .collect()
    }
    /// Promise an export that [`Plugin::install`] must register exactly once.
    pub fn provides<T: Send + Sync + 'static>(mut self) -> Self {
        self.provides.push(Key::of::<T>());
        self
    }
}

/// A linked plugin installed into a fresh scope on each activation.
#[async_trait]
pub trait Plugin: Send + Sync {
    /// Describe dependencies without acquiring resources or performing I/O.
    fn manifest(&self) -> Manifest;
    /// Register exports and attach resources to [`Context::scope`]. On error,
    /// the host closes the candidate scope and keeps the prior graph.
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
    /// Access the lifetime shared by this installation and its child scopes.
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    /// Publish a declared export in the candidate registry and this scope.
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
        let value = Arc::new(value);
        self.scope.bind(value.clone())?;
        self.services.insert(key.id, value);
        Ok(())
    }
    /// Read a declared optional service. An unknown declaration is an error.
    pub fn optional<T: Send + Sync + 'static>(&self) -> Result<Option<Arc<T>>> {
        let key = Key::of::<T>();
        ensure!(
            self.manifest.optional.contains(&key),
            "undeclared optional dependency {}",
            key.name
        );
        self.services
            .contains_key(&key.id)
            .then(|| get(self.services))
            .transpose()
    }
    /// Resolve a required input declared by [`Manifest::requires`].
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

async fn install_checked(
    plugin: &dyn Plugin,
    manifest: &Manifest,
    services: &mut Registry,
    scope: Scope,
) -> Result<()> {
    let mut ctx = Context {
        manifest,
        services,
        scope,
    };
    plugin.install(&mut ctx).await?;
    ensure!(!ctx.scope.is_closed(), "plugin closed its own scope");
    for key in &manifest.provides {
        ensure!(
            ctx.services.contains_key(&key.id),
            "missing export {}",
            key.name
        );
    }
    Ok(())
}
