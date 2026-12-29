use serde::Deserialize;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use x_app::sdk::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
}

fn extension() -> ToolPlugin {
    let seen = AtomicUsize::new(0);
    ToolPlugin::new("example").root_handler(Spec {
        name:"welcome".into(),description:"Greet a visitor".into(),
        schema:json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]})
    },move |q:Input|{
        let index=seen.fetch_add(1,Ordering::Relaxed);
        async move {Ok(json!({"name":q.name,"index":index}))}
    })
}

fn fixture() -> Result<Application> {
    Application::new(serde_json::from_value(json!({
        "model":{"model":"test","protocol":"chat","endpoint":"http://127.0.0.1:1","tools":true},
        "allow":["welcome"]
    }))?)
}

#[tokio::test]
async fn clones_make_scoped_tools_and_guards_run_first() -> Result<()> {
    let app = fixture()?.with_plugin(|| Ok(extension()));
    let left = app.ephemeral("a").await?;
    let right = app.clone().ephemeral("b").await?;
    let registry = |session: &Session| session.generation().unwrap().service::<Registry>();
    let a = registry(&left)?;
    let b = registry(&right)?;
    assert!(a.list_for(false).is_empty());
    let greet = |r: Arc<Registry>, name: &'static str| async move {
        r.invoke(
            "welcome",
            json!({"name":name}),
            r.invocation_timeout("welcome"),
        )
        .await
    };
    let owner = left.generation().unwrap().fork()?;
    a.guards.on(&owner, |_| anyhow::bail!("denied"))?;
    assert!(greet(a.clone(), "a").await.is_err());
    owner.close().await?;
    assert_eq!(greet(a.clone(), "a").await?["index"], 0);
    assert_eq!(greet(a.clone(), "b").await?["index"], 1);
    left.close().await?;
    assert!(a.list().is_empty());
    assert_eq!(greet(b, "a").await?["index"], 0);
    right.close().await?;
    Ok(())
}

#[tokio::test]
async fn duplicate_factories_fail_before_dispatch() -> Result<()> {
    let app = fixture()?
        .with_plugin(|| Ok(extension()))
        .with_plugin(|| Ok(extension()));
    assert!(app.ephemeral("rejected").await.is_err());
    Ok(())
}
