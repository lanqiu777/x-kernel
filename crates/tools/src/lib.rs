//! Capability allowlist and small, scoped tool registry.
//!
//! A host grants names independently of installing tools. Keep the owner
//! alive until all calls finish. An invocation already holding a tool handle
//! can finish even after its registration is removed.
//!
//! ```
//! use anyhow::Result;
//! use serde_json::json;
//! use x_kernel::Kernel;
//! use x_tools::{Registry, Tools};
//!
//! # #[tokio::main]
//! # async fn main() -> Result<()> {
//! let mut kernel = Kernel::default();
//! kernel.replace(vec![Box::new(Tools(vec!["calculate".into()]))]).await?;
//! let tools = kernel.current().unwrap().service::<Registry>()?;
//! let output = tools.invoke(
//!     "calculate", json!({"a": 2, "b": 3, "op": "add"}),
//!     tools.invocation_timeout("calculate"),
//! ).await?;
//! assert_eq!(output["result"].as_f64(), Some(5.0));
//! kernel.shutdown().await?;
//! assert!(tools.list().is_empty());
//! # Ok(())
//! # }
//! ```
#![deny(missing_docs)]
#![forbid(unsafe_code)]
mod basic;
pub use basic::BASIC_TOOLS;
mod rpc;
mod schema;
mod skills;
mod workspace;
use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
pub use rpc::{Server, ServerConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use skills::{Metadata, Skills};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, RwLock, Weak},
    time::Duration,
};
pub use workspace::{Workspace, WorkspaceRoot, WorkspaceSnapshot};
use x_kernel::{Context, Event, Hook, Manifest, Plugin, Scope};

/// Public declaration used for discovery, request compilation and input checks.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spec {
    /// Registry identifier, unique among active registrations.
    pub name: String,
    /// Model-visible purpose. Keep credentials and private parameters out.
    #[serde(default)]
    pub description: String,
    /// Object-root input schema. Unsupported keywords fail at registration.
    #[serde(rename = "inputSchema")]
    pub schema: Value,
}

/// Host implementation called after input validation and policy checks.
#[async_trait]
pub trait Tool: Send + Sync {
    /// Host extensions can reserve tools for the team's root even when an
    /// unconfigured worker would normally inherit all ordinary tools.
    fn root_only(&self) -> bool {
        false
    }
    /// Suggested wall-clock deadline for a host-driven invocation, including
    /// any user approval. Hosts may still pass a stricter limit to the registry.
    fn invocation_timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
    /// Execute once. The caller may drop the future on timeout or cancellation.
    /// Implementations own any needed cleanup of external resources.
    async fn call(&self, input: Value) -> Result<Value>;
}
type Entry = (Spec, Arc<dyn Tool>);

/// Metadata for an invocation that reached the implementation.
#[derive(Debug)]
pub struct Completed {
    /// Name of the invoked registration.
    pub tool: String,
    /// True if the tool returned a value before the deadline.
    pub success: bool,
}

/// Guard input for one schema-validated call. Treat its payload as private.
pub struct Invocation {
    /// Registry identifier, unique among active registrations.
    pub name: String,
    /// Original arguments, available to trusted policy hooks.
    pub input: Value,
}

/// Thread-safe registration, allowlist and dispatch for one plugin graph.
#[derive(Default)]
pub struct Registry {
    entries: RwLock<BTreeMap<String, Entry>>,
    allowed: RwLock<BTreeSet<String>>,
    /// Completion notifications include errors and timeouts but exclude denied requests.
    pub completed: Event<Completed>,
    /// Ordered guards. The first error stops dispatch.
    pub guards: Hook<Invocation, Result<()>>,
}

impl Registry {
    /// Replace the entire allowlist without changing installed registrations.
    pub fn permit(&self, names: impl IntoIterator<Item = String>) {
        *self.allowed.write().unwrap() = names.into_iter().collect();
    }

    /// Install a declaration and implementation until the owner closes.
    /// Reject invalid names, unsupported schemas and active duplicates.
    /// A registration still requires a separate [Registry::permit] grant.
    pub fn register(
        self: &Arc<Self>,
        owner: &Scope,
        spec: Spec,
        tool: Arc<dyn Tool>,
    ) -> Result<()> {
        let name = spec.name.clone();
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "invalid tool name"
        );
        ensure!(
            spec.schema["type"] == "object",
            "expected object input schema"
        );
        schema::check(&spec.schema)?;
        let weak: Weak<Self> = Arc::downgrade(self);
        let mut map = self.entries.write().unwrap();
        ensure!(!map.contains_key(&name), "duplicate tool {name}");
        owner.defer(move || async move {
            if let Some(registry) = weak.upgrade() {
                let removed = registry.entries.write().unwrap().remove(&name);
                drop(removed);
            }
            Ok(())
        })?;
        map.insert(spec.name.clone(), (spec, tool));
        Ok(())
    }

    /// List all granted registered tools visible to the root, ordered by name.
    pub fn list(&self) -> Vec<Spec> {
        self.list_for(true)
    }

    /// Exclude root-only tools when constructing the worker view.
    pub fn list_for(&self, root: bool) -> Vec<Spec> {
        let allowed = self.allowed.read().unwrap();
        self.entries
            .read()
            .unwrap()
            .values()
            .filter(|(s, tool)| allowed.contains(&s.name) && (root || !tool.root_only()))
            .map(|(s, _)| s.clone())
            .collect()
    }

    /// Ask the registered implementation how long its invocation may need.
    /// The host's enclosing step deadline still applies.
    pub fn invocation_timeout(&self, name: &str) -> Duration {
        let entry = self.entries.read().unwrap().get(name).cloned();
        entry.map_or(Duration::from_secs(30), |(_, tool)| {
            tool.invocation_timeout()
        })
    }

    /// Require an allowed registration, validate input, run guards and then
    /// time out the tool future after the supplied duration. Hosts must also
    /// check the caller's role against [Registry::list_for] before dispatch.
    pub async fn invoke(&self, name: &str, input: Value, timeout: Duration) -> Result<Value> {
        ensure!(
            self.allowed.read().unwrap().contains(name),
            "tool denied: {name}"
        );
        let (spec, tool) = self
            .entries
            .read()
            .unwrap()
            .get(name)
            .cloned()
            .context("tool unavailable")?;
        schema::validate(&spec.schema, &input)?;
        let invocation = Invocation {
            name: name.to_owned(),
            input,
        };
        self.guards.check(&invocation)?;
        let result = tokio::time::timeout(timeout, tool.call(invocation.input))
            .await
            .context("tool timeout")
            .and_then(|r| r);
        self.completed.emit(&Completed {
            tool: name.to_owned(),
            success: result.is_ok(),
        });
        result
    }
}

/// Plugin providing a [Registry] with the specified grants and matching built-ins.
pub struct Tools(pub Vec<String>);
#[async_trait]
impl Plugin for Tools {
    fn manifest(&self) -> Manifest {
        Manifest::new("tools").provides::<Registry>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let registry = Registry::default();
        registry.permit(self.0.clone());
        ctx.provide(registry)?;
        let registry = ctx.scope().service::<Registry>()?;
        basic::install(&registry, ctx.scope(), &self.0)
    }
}
