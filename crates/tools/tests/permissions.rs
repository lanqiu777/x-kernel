use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use x_kernel::Scope;
use x_tools::{Registry, Spec, Tool};
struct Echo;
#[async_trait]
impl Tool for Echo {
    async fn call(&self, v: Value) -> Result<Value> {
        Ok(v)
    }
}
#[tokio::test]
async fn deny_by_default_then_revoke() -> Result<()> {
    let scope = Scope::default();
    let tools = Arc::new(Registry::default());
    let spec = Spec {
        name: "echo".into(),
        schema: json!({"type":"object","required":["key"]}),
        description: "test".into(),
    };
    tools.register(&scope, spec.clone(), Arc::new(Echo))?;
    assert!(tools.register(&scope, spec, Arc::new(Echo)).is_err());
    let input = json!({"key":"value"});
    let call = || tools.invoke("echo", input.clone(), Duration::from_secs(1));
    assert!(call().await.is_err());
    tools.permit(["echo".into()]);
    assert_eq!(call().await?, input);
    assert!(
        tools
            .invoke("echo", json!({}), Duration::from_secs(1))
            .await
            .is_err()
    );
    let guards = scope.fork()?;
    tools.guards.on(&guards, |_| anyhow::bail!("blocked"))?;
    assert!(call().await.is_err());
    guards.close().await?;
    assert_eq!(call().await?, input);
    tools.permit([]);
    assert!(call().await.is_err());
    scope.close().await?;
    tools.permit(["echo".into()]);
    assert!(tools.list().is_empty());
    Ok(())
}
