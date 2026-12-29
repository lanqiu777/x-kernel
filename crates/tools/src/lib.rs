//! Capability allowlist and small, scoped tool registry.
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub schema: Value,
}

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
    async fn call(&self, input: Value) -> Result<Value>;
}
type Entry = (Spec, Arc<dyn Tool>);

#[derive(Debug)]
pub struct Completed {
    pub tool: String,
    pub success: bool,
}

pub struct Invocation {
    pub name: String,
    pub input: Value,
}

#[derive(Default)]
pub struct Registry {
    entries: RwLock<BTreeMap<String, Entry>>,
    allowed: RwLock<BTreeSet<String>>,
    pub completed: Event<Completed>,
    pub guards: Hook<Invocation, Result<()>>,
}

impl Registry {
    pub fn permit(&self, names: impl IntoIterator<Item = String>) {
        *self.allowed.write().unwrap() = names.into_iter().collect();
    }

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

    pub fn list(&self) -> Vec<Spec> {
        self.list_for(true)
    }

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
