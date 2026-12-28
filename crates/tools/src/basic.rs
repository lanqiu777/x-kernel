//! Local, side-effect-free tools. No command evaluation, network access or
//! filesystem access. Registration alone does not grant a tool to a role.
use crate::{Registry, Spec, Tool};
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use x_kernel::Scope;

/// Built-in capabilities available to hosts that choose to grant them.
pub const BASIC_TOOLS: [&str; 2] = ["current_time", "calculate"];

struct Clock;
#[async_trait]
impl Tool for Clock {
    async fn call(&self, _: Value) -> Result<Value> {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        Ok(json!({"unix_seconds":seconds,"timezone":"UTC"}))
    }
}

struct Calculate;
#[async_trait]
impl Tool for Calculate {
    async fn call(&self, args: Value) -> Result<Value> {
        let a = args["a"].as_f64().context("expected a number")?;
        let b = args["b"].as_f64().context("expected a number")?;
        let value = match args["op"].as_str() {
            Some("add") => a + b,
            Some("subtract") => a - b,
            Some("multiply") => a * b,
            Some("divide") if b == 0.0 => return Ok(json!({"error":"division by zero"})),
            Some("divide") => a / b,
            _ => anyhow::bail!("unknown operation"),
        };
        if !value.is_finite() {
            return Ok(json!({"error":"non-finite result"}));
        }
        Ok(json!({"result":value}))
    }
}

pub(super) fn install(registry: &Arc<Registry>, owner: &Scope, allow: &[String]) -> Result<()> {
    if allow.iter().any(|s| s == BASIC_TOOLS[0]) {
        registry.register(
            owner,
            Spec {
                name: BASIC_TOOLS[0].into(),
                description: "Get current UTC Unix time in seconds.".into(),
                schema: json!({"type":"object","properties":{},"additionalProperties":false}),
            },
            Arc::new(Clock),
        )?;
    }
    if allow.iter().any(|s| s == BASIC_TOOLS[1]) {
        registry.register(
            owner,
            Spec {
                name: BASIC_TOOLS[1].into(),
                description: "Compute a single binary arithmetic operation on a and b using f64."
                    .into(),
                schema: json!({
                    "type":"object","additionalProperties":false,
                    "required":["op","a","b"],
                    "properties":{
                        "op":{"type":"string","enum":["add","subtract","multiply","divide"]},
                        "a":{"type":"number"},"b":{"type":"number"}
                    }
                }),
            },
            Arc::new(Calculate),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[tokio::test]
    async fn validation_and_lifetime_are_shared_with_plugin_tools() -> Result<()> {
        let owner = Scope::default();
        let registry = Arc::new(Registry::default());
        let allow = BASIC_TOOLS.map(str::to_owned);
        install(&registry, &owner, &allow)?;
        assert!(registry.list().is_empty());
        registry.permit(allow);
        let calc = |args| registry.invoke("calculate", args, Duration::from_secs(1));
        assert_eq!(
            calc(json!({"op":"divide","a":42,"b":2})).await?["result"],
            21.0
        );
        assert!(calc(json!({"op":"divide","a":42,"b":0})).await?["error"].is_string());
        assert!(
            calc(json!({"op":"add","a":1,"b":2,"extra":3}))
                .await
                .is_err()
        );
        assert!(
            registry
                .invoke("current_time", json!({}), Duration::from_secs(1))
                .await?["unix_seconds"]
                .is_u64()
        );
        owner.close().await?;
        assert!(registry.list().is_empty());
        Ok(())
    }
}
