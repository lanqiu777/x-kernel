//! Map the negotiated MCP catalog to individually permissioned Registry tools.
use super::Server;
use crate::{Spec, Tool};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, sync::Arc};

const READ: &str = "mcp_read_resource";
const PROMPT: &str = "mcp_prompt_";

#[derive(Deserialize)]
struct Resource {
    uri: String,
}

#[derive(Deserialize)]
struct Prompt {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    arguments: Vec<Argument>,
}

#[derive(Deserialize)]
struct Argument {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    required: bool,
}

enum Operation {
    Call(String),
    Read,
    Get(String),
}

struct Remote {
    server: Arc<Server>,
    op: Operation,
}

#[async_trait]
impl Tool for Remote {
    async fn call(&self, input: Value) -> Result<Value> {
        match &self.op {
            Operation::Call(name) => {
                let value = self
                    .server
                    .request("tools/call", json!({"name":name,"arguments":input}))
                    .await?;
                ensure!(value["isError"] != true, "remote tool failed");
                ensure!(value["content"].is_array(), "missing tool content");
                Ok(value)
            }
            Operation::Read => {
                // The Registry checks the exact URI enum before dispatch.
                let uri = input["uri"].as_str().context("missing resource URI")?;
                let value = self
                    .server
                    .request("resources/read", json!({"uri":uri}))
                    .await?;
                let contents = value["contents"]
                    .as_array()
                    .context("missing resource contents")?;
                ensure!(
                    contents.iter().all(|item| item["uri"] == uri
                        && (item["text"].is_string() ^ item["blob"].is_string())),
                    "unexpected resource contents"
                );
                Ok(value)
            }
            Operation::Get(name) => {
                let value = self
                    .server
                    .request("prompts/get", json!({"name":name,"arguments":input}))
                    .await?;
                ensure!(value["messages"].is_array(), "missing prompt messages");
                Ok(value)
            }
        }
    }
}

impl Server {
    pub(super) async fn catalog(self: &Arc<Self>) -> Result<Vec<(Spec, Arc<dyn Tool>)>> {
        let mut entries = vec![];
        let mut add = |spec, op| {
            let tool: Arc<dyn Tool> = Arc::new(Remote {
                server: self.clone(),
                op,
            });
            entries.push((spec, tool));
        };
        for spec in self.list::<Spec>("tools").await? {
            ensure!(
                !spec.name.is_empty() && spec.name != READ && !spec.name.starts_with(PROMPT),
                "empty or reserved MCP tool name"
            );
            let op = Operation::Call(spec.name.clone());
            add(spec, op);
        }
        let mut uris = BTreeSet::new();
        for resource in self.list::<Resource>("resources").await? {
            ensure!(
                !resource.uri.is_empty() && uris.insert(resource.uri),
                "empty or duplicate resource URI"
            );
        }
        if !uris.is_empty() {
            add(
                Spec {
                    name: READ.into(),
                    description: "Read one listed MCP resource by exact URI".into(),
                    schema: json!({
                        "type":"object", "additionalProperties":false, "required":["uri"],
                        "properties":{"uri":{"type":"string","enum":uris}}
                    }),
                },
                Operation::Read,
            );
        }
        for prompt in self.list::<Prompt>("prompts").await? {
            ensure!(!prompt.name.is_empty(), "empty prompt name");
            let mut properties = Map::new();
            let mut required = vec![];
            for arg in prompt.arguments {
                ensure!(
                    !arg.name.is_empty() && !properties.contains_key(&arg.name),
                    "empty or duplicate prompt argument"
                );
                properties.insert(
                    arg.name.clone(),
                    json!({"type":"string","description":arg.description}),
                );
                if arg.required {
                    required.push(arg.name);
                }
            }
            add(
                Spec {
                    name: format!("{PROMPT}{}", prompt.name),
                    description: prompt.description,
                    schema: json!({
                        "type":"object", "additionalProperties":false,
                        "required":required, "properties": properties
                    }),
                },
                Operation::Get(prompt.name),
            );
        }
        Ok(entries)
    }
}
