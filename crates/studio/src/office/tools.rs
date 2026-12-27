//! Optional cross-session capabilities. The sender is bound by the host.
//! Models can propose delivery, never accept mail or change the graph.
use super::{Office, valid};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::sync::Arc;
use x_app::Session;
use x_kernel::{Scope, async_trait};
use x_tools::{Registry, Spec, Tool};

const CONTACTS: &str = "session_contacts";
const SEND: &str = "session_send";

struct Bridge {
    id: String,
    office: Office,
    send: bool,
}

#[async_trait]
impl Tool for Bridge {
    fn root_only(&self) -> bool {
        true
    }
    async fn call(&self, input: Value) -> Result<Value> {
        if !self.send {
            let contacts = self.office.contacts(self.id.clone()).await?;
            return Ok(json!({"contacts":contacts.into_iter().map(|(id,relation)|
                json!({"id":id,"relation":relation})).collect::<Vec<_>>()}));
        }
        let text = input["text"].as_str().context("expected text")?;
        let to = input["to"].as_str().context("expected recipient")?;
        if valid(text)
            && let Some(id) = self
                .office
                .enqueue(self.id.clone(), to.into(), text.into(), true)
                .await?
        {
            return Ok(json!({"id":id,"status":"pending_user_approval"}));
        }
        Ok(json!({"status":"rejected","reason":"check contact, text size or inbox capacity"}))
    }
}

pub fn attach(
    session: &Session,
    owner: &Scope,
    office: &Office,
    id: &str,
    allowed: &[String],
) -> Result<()> {
    let registry = session
        .generation()
        .context("missing generation")?
        .service::<Registry>()?;
    for (name, description, properties, required) in [
        (
            CONTACTS,
            "List only directly linked sessions by opaque id and relation.",
            json!({}),
            json!([]),
        ),
        (
            SEND,
            "Propose a message to a direct session contact. Requires human approval before delivery. Do not send secrets.",
            json!({"to":{"type":"string"},"text":{"type":"string"}}),
            json!(["to", "text"]),
        ),
    ] {
        let spec = Spec {
            name: name.into(),
            description: description.into(),
            schema: json!({
                "type": "object", "properties": properties,
                "required": required, "additionalProperties": false
            }),
        };
        let tool = Bridge {
            id: id.into(),
            office: office.clone(),
            send: name == SEND,
        };
        registry.register(owner, spec, Arc::new(tool))?;
    }
    registry.permit(
        allowed
            .iter()
            .cloned()
            .chain([CONTACTS.into(), SEND.into()]),
    );
    Ok(())
}
