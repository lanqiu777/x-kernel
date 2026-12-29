//! A role sees only granted metadata. Documents are read on demand.
use crate::{ModelDriver, team};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use x_agent::Agent;
use x_model::{Call, Tool};
use x_tools::Skills;

pub const READ: &str = "load_skill";

/// Skill catalog with the root grants and preloaded instruction text.
#[derive(Default, Clone)]
pub struct Library {
    /// Discovered skill documents and references.
    pub catalog: Skills,
    /// Ordered names authorized for on-demand use without a role override.
    pub available: Vec<String>,
    /// Instructions loaded eagerly for agents without a role override.
    pub shared: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    name: String,
    reference: Option<String>,
}
impl ModelDriver {
    fn grants<'a>(&'a self, agent: &Agent) -> Result<&'a [String]> {
        Ok(match team::role_config(self, agent)? {
            Some(role) => &role.skills,
            None => &self.library.available,
        })
    }
    pub(crate) fn add_skills(
        &self,
        agent: &Agent,
        tools: &mut Vec<Tool>,
        instructions: &mut String,
    ) -> Result<()> {
        if team::role_config(self, agent)?.is_none() {
            instructions.push_str(&self.library.shared);
        }
        let allowed = self.grants(agent)?;
        if allowed.is_empty() {
            return Ok(());
        }
        let metadata = allowed
            .iter()
            .map(|name| self.library.catalog.metadata(name))
            .collect::<Result<Vec<_>>>()?;
        instructions.push_str(
            "\nAvailable skills in dependency order. Load required documents before use.\n",
        );
        instructions.push_str(&serde_json::to_string(&metadata)?);
        tools.push(Tool{
            name:READ.into(),
            description:"Read a granted SKILL.md or one of its declared references.".into(),
            schema:json!({"type":"object","required":["name"],"additionalProperties":false,
                "properties":{"name":{"type":"string","enum":allowed},"reference":{"type":"string"}}})
        });
        Ok(())
    }
    pub(crate) async fn read_skill(&self, agent: &Agent, call: &Call) -> Result<Value> {
        let selection: Selection = serde_json::from_value(call.args.clone())?;
        ensure!(
            self.grants(agent)?.contains(&selection.name),
            "skill denied"
        );
        let text = match selection.reference {
            None => self.library.catalog.load(&selection.name).await?,
            Some(path) => {
                self.library
                    .catalog
                    .reference(&selection.name, &path)
                    .await?
            }
        };
        Ok(Value::String(text))
    }
}
