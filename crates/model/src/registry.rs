use crate::{Client, Request};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

/// Explicitly ordered selection before a new call series. Once selected,
/// retain the returned client for the entire series, including tool results.
#[derive(Default, Clone)]
pub struct Models(BTreeMap<String, Arc<Client>>);

impl Models {
    /// Register a nonempty unique alias. Existing bindings are immutable.
    pub fn insert(&mut self, name: impl Into<String>, client: Client) -> Result<()> {
        let name = name.into();
        ensure!(
            !name.is_empty() && !self.0.contains_key(&name),
            "empty or duplicate model alias"
        );
        self.0.insert(name, Arc::new(client));
        Ok(())
    }

    /// Look up a registered deployment by alias.
    pub fn get(&self, name: &str) -> Result<Arc<Client>> {
        self.0
            .get(name)
            .cloned()
            .with_context(|| format!("unknown model alias {name}"))
    }

    /// Pick the first deployment that compiles the request locally, before tool rounds begin.
    pub fn select(&self, order: &[&str], request: &Request) -> Result<Arc<Client>> {
        ensure!(
            request.turns.is_empty(),
            "select a model before generating tool calls"
        );
        let mut reasons = vec![];
        for &name in order {
            let client = self.get(name)?;
            match client.profile().compile(request) {
                Ok(_) => return Ok(client),
                Err(e) => reasons.push(format!("{name}: {e}")),
            }
        }
        anyhow::bail!("no compatible profile: {}", reasons.join(", "))
    }
}

#[async_trait::async_trait]
impl x_kernel::Plugin for Models {
    fn manifest(&self) -> x_kernel::Manifest {
        x_kernel::Manifest::new("models").provides::<Models>()
    }
    async fn install(&self, ctx: &mut x_kernel::Context<'_>) -> Result<()> {
        ctx.provide(self.clone())
    }
}
