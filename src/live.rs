//! Incremental installation for plugins linked into the process.
//! Updates require exclusive access. Reused plugins keep their original scopes.
use crate::{Manifest, Plugin, Registry, Result, Scope, get, install_checked, resolver::resolve};
use anyhow::{Context, ensure};
use std::{collections::HashMap, fmt, sync::Arc};

/// The host already published its new state. Retrying the update could repeat
/// side effects. Inspect via `err.is::<CommittedCleanupError>()`.
#[derive(Debug)]
pub struct CommittedCleanupError(String);
impl fmt::Display for CommittedCleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "update committed, retired plugin cleanup failed: {}",
            self.0
        )
    }
}
impl std::error::Error for CommittedCleanupError {}

/// Current activation state of a known definition in a [`LiveHost`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginStatus {
    /// Explicitly disabled, keeping its definition available for later use.
    Disabled,
    /// Enabled, awaiting required inputs.
    Pending {
        /// Type names of missing direct requirements in declaration order.
        missing: Vec<&'static str>,
    },
    /// Installed and included in the published graph.
    Active,
}

#[derive(Clone)]
struct Definition {
    plugin: Arc<dyn Plugin>,
    manifest: Manifest,
    enabled: bool,
}
impl Definition {
    fn new(plugin: Box<dyn Plugin>) -> Self {
        Self {
            manifest: plugin.manifest(),
            plugin: plugin.into(),
            enabled: true,
        }
    }
}

#[derive(Clone)]
struct Activation {
    scope: Scope,
    inputs: Registry,
    plugin: Arc<dyn Plugin>,
}
impl Activation {
    fn matches(&self, plugin: &Arc<dyn Plugin>, inputs: &Registry) -> bool {
        !self.scope.is_closed()
            && Arc::ptr_eq(&self.plugin, plugin)
            && self.inputs.len() == inputs.len()
            && inputs
                .iter()
                .all(|(id, v)| self.inputs.get(id).is_some_and(|old| Arc::ptr_eq(old, v)))
    }
}

/// Retain exports until their cleanup actions have finished. If the caller
/// drops an update future halfway through, finish rollback on the runtime.
#[derive(Default)]
struct Retire {
    scopes: Vec<(String, Scope)>,
    exports: Registry,
}
impl Retire {
    async fn drain(&mut self) -> Result<()> {
        let mut errors = vec![];
        while let Some((name, scope)) = self.scopes.last() {
            if let Err(e) = scope.close().await {
                errors.push(format!("{name}: {e:#}"));
            }
            self.scopes.pop();
        }
        ensure!(errors.is_empty(), "{}", errors.join(" | "));
        Ok(())
    }
}
impl Drop for Retire {
    fn drop(&mut self) {
        if !self.scopes.is_empty()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let scopes = std::mem::take(&mut self.scopes);
            let exports = std::mem::take(&mut self.exports);
            runtime.spawn(async move {
                for (_, scope) in scopes.into_iter().rev() {
                    let _ = scope.close().await;
                }
                drop(exports);
            });
        }
    }
}

/// A host for long-lived, mutable plugin compositions. Missing required
/// services park the plugin. A failed install leaves the previous graph active.
/// An error labelled "committed" reports a teardown failure *after* publication.
#[derive(Default)]
pub struct LiveHost {
    definitions: Vec<Definition>,
    services: Registry,
    order: Vec<String>,
    active: HashMap<String, Activation>,
}

impl LiveHost {
    /// Read a typed export from the active graph.
    pub fn service<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        get(&self.services)
    }
    /// Inspect active plugin names in dependency order.
    pub fn order(&self) -> &[String] {
        &self.order
    }
    /// Inspect any definition, returning [`None`] for an unknown name.
    pub fn status(&self, name: &str) -> Option<PluginStatus> {
        let def = self.definitions.iter().find(|d| d.manifest.name == name)?;
        Some(if !def.enabled {
            PluginStatus::Disabled
        } else if self.active.contains_key(name) {
            PluginStatus::Active
        } else {
            let missing = def
                .manifest
                .requires
                .iter()
                .filter(|k| !self.services.contains_key(&k.id))
                .map(|k| k.name)
                .collect();
            PluginStatus::Pending { missing }
        })
    }
    fn index(&self, name: &str) -> Result<usize> {
        self.definitions
            .iter()
            .position(|d| d.manifest.name == name)
            .with_context(|| format!("unknown plugin {name}"))
    }
    /// Add an enabled definition and activate any newly satisfied consumers.
    pub async fn install(&mut self, plugin: Box<dyn Plugin>) -> Result<()> {
        let mut next = self.definitions.clone();
        next.push(Definition::new(plugin));
        self.apply(next).await
    }
    /// Replace an existing definition by manifest name, keeping its enabled flag.
    pub async fn replace(&mut self, plugin: Box<dyn Plugin>) -> Result<()> {
        let mut updated = Definition::new(plugin);
        let index = self.index(&updated.manifest.name)?;
        let mut next = self.definitions.clone();
        updated.enabled = next[index].enabled;
        next[index] = updated;
        self.apply(next).await
    }
    /// Retire this instance and park consumers that require its exports.
    pub async fn disable(&mut self, name: &str) -> Result<()> {
        self.set_enabled(name, false).await
    }
    /// Allow the definition to activate once its requirements are available.
    pub async fn enable(&mut self, name: &str) -> Result<()> {
        self.set_enabled(name, true).await
    }
    async fn set_enabled(&mut self, name: &str, enabled: bool) -> Result<()> {
        let mut next = self.definitions.clone();
        next[self.index(name)?].enabled = enabled;
        self.apply(next).await
    }
    /// Remove a definition and recompute consumers of its exports.
    pub async fn uninstall(&mut self, name: &str) -> Result<()> {
        let mut next = self.definitions.clone();
        next.remove(self.index(name)?);
        self.apply(next).await
    }
    /// Clear all definitions and retire active plugins in reverse order.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.apply(Vec::new()).await
    }

    async fn apply(&mut self, definitions: Vec<Definition>) -> Result<()> {
        let specs: Vec<_> = definitions.iter().map(|d| d.manifest.clone()).collect();
        let plan = resolve(&specs, true)?;
        let mut staged = Retire::default();
        let mut active = HashMap::new();
        let mut order = Vec::new();
        for i in plan {
            let def = &definitions[i];
            let m = &def.manifest;
            if !def.enabled
                || m.requires
                    .iter()
                    .any(|k| !staged.exports.contains_key(&k.id))
            {
                continue;
            }
            let inputs = m.inputs(&staged.exports);
            let instance = if let Some(old) = self
                .active
                .get(&m.name)
                .filter(|a| a.matches(&def.plugin, &inputs))
            {
                for key in &m.provides {
                    staged
                        .exports
                        .insert(key.id, self.services[&key.id].clone());
                }
                old.clone()
            } else {
                let scope = Scope::with_services(inputs.clone());
                staged.scopes.push((m.name.clone(), scope.clone()));
                if let Err(error) =
                    install_checked(def.plugin.as_ref(), m, &mut staged.exports, scope.clone())
                        .await
                {
                    let mut failure = error.context(format!("install {}", m.name));
                    if let Err(cleanup) = staged.drain().await {
                        failure = failure.context(format!("rollback failed: {cleanup:#}"));
                    }
                    return Err(failure);
                }
                Activation {
                    scope,
                    inputs,
                    plugin: def.plugin.clone(),
                }
            };
            active.insert(m.name.clone(), instance);
            order.push(m.name.clone());
        }

        // All fallible installation has finished. Swap before the first await.
        let mut retired = self.retire_except(&active);
        self.definitions = definitions;
        self.active = active;
        self.order = order;
        self.services = std::mem::take(&mut staged.exports);
        staged.scopes.clear();
        retired
            .drain()
            .await
            .map_err(|e| CommittedCleanupError(format!("{e:#}")).into())
    }

    fn retire_except(&mut self, keep: &HashMap<String, Activation>) -> Retire {
        let mut retired = Retire {
            exports: std::mem::take(&mut self.services),
            scopes: Vec::new(),
        };
        for name in &self.order {
            let old = &self.active[name];
            if !keep
                .get(name)
                .is_some_and(|next| old.scope.same_owner(&next.scope))
            {
                retired.scopes.push((name.clone(), old.scope.clone()));
            }
        }
        retired
    }
}
impl Drop for LiveHost {
    fn drop(&mut self) {
        drop(self.retire_except(&HashMap::new()));
    }
}
