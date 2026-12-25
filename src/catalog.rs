//! Factories are linked into the host. Profiles choose instances at runtime.
use crate::{Generation, Kernel, Plugin, Result};
use anyhow::{Context, ensure};
use std::collections::BTreeMap;

type Factory<C> = Box<dyn Fn(&C) -> Result<Box<dyn Plugin>> + Send + Sync>;

pub struct Catalog<C> {
    factories: BTreeMap<String, Factory<C>>,
}

impl<C> Default for Catalog<C> {
    fn default() -> Self {
        Self {
            factories: BTreeMap::new(),
        }
    }
}

impl<C> Catalog<C> {
    pub fn register(
        &mut self,
        key: impl Into<String>,
        make: impl Fn(&C) -> Result<Box<dyn Plugin>> + Send + Sync + 'static,
    ) -> Result<()> {
        let key = key.into();
        ensure!(
            !key.trim().is_empty() && !self.factories.contains_key(&key),
            "empty or duplicate factory: {key}"
        );
        self.factories.insert(key, Box::new(make));
        Ok(())
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    /// Factories must be side-effect free. Acquire resources only in install.
    pub async fn mount(
        &self,
        kernel: &mut Kernel,
        profile: &[(String, C)],
    ) -> Result<Option<Generation>> {
        let mut plugins = Vec::with_capacity(profile.len());
        for (key, options) in profile {
            let factory = self
                .factories
                .get(key)
                .with_context(|| format!("unknown plugin {key}"))?;
            plugins.push(factory(options).with_context(|| format!("configure {key}"))?);
        }
        kernel.replace(plugins).await
    }
}
