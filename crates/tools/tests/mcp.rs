use anyhow::Result;
use serde_json::{Value, json};
use std::{env, sync::Arc, time::Duration};
use x_kernel::Kernel;
use x_tools::{Registry, Server, ServerConfig, Tools};

const READ: &str = "docs__mcp_read_resource";
const PROMPT: &str = "docs__mcp_prompt_second";
const SECOND: &str = "docs__second";
const FIRST: &str = "docs__first";

fn config(mode: &str) -> ServerConfig {
    let python = env::split_paths(&env::var_os("PATH").unwrap())
        .map(|p| p.join("python3"))
        .find(|p| p.is_file())
        .expect("Python 3 is needed for MCP fixture tests");
    ServerConfig {
        name: "docs".into(),
        executable: python.canonicalize().unwrap(),
        args: vec![
            "-I".into(),
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp.py").into(),
            mode.into(),
        ],
    }
}

async fn mount(mode: &str) -> Result<(Kernel, Arc<Registry>)> {
    let mut kernel = Kernel::default();
    kernel
        .replace(vec![Box::new(config(mode)), Box::new(Tools(vec![]))])
        .await?;
    let registry = kernel.current().unwrap().service::<Registry>()?;
    Ok((kernel, registry))
}

async fn call(registry: &Registry, name: &str, input: Value) -> Result<Value> {
    registry.invoke(name, input, Duration::from_secs(3)).await
}

#[tokio::test]
async fn paginate_all_features_and_enforce_permissions_and_arguments() -> Result<()> {
    let (mut kernel, registry) = mount("full").await?;
    assert!(registry.list().is_empty());
    assert!(
        call(&registry, READ, json!({"uri":"local://first"}))
            .await
            .is_err()
    );
    registry.permit([READ, PROMPT, SECOND, FIRST].map(str::to_string));
    assert_eq!(registry.list().len(), 4);
    let err = call(&registry, FIRST, json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("-32602") && !err.contains("confidential"));
    assert_eq!(
        call(&registry, SECOND, json!({})).await?["content"][0]["text"],
        "second"
    );
    for uri in ["file:///outside", "local://second/", "local://unknown"] {
        assert!(call(&registry, READ, json!({"uri":uri})).await.is_err());
    }
    for uri in ["local://first", "local://second"] {
        assert_eq!(
            call(&registry, READ, json!({"uri":uri})).await?["contents"][0]["uri"],
            uri
        );
    }
    for input in [
        json!({}),
        json!({"who":42}),
        json!({"who":"A","extra":"no"}),
    ] {
        assert!(call(&registry, PROMPT, input).await.is_err());
    }
    let result = call(&registry, PROMPT, json!({"who":"A","language":"en"})).await?;
    assert_eq!(result["messages"][0]["content"]["text"], "second A");
    registry.permit([READ.to_string()]);
    assert!(call(&registry, PROMPT, json!({"who":"A"})).await.is_err());
    kernel.shutdown().await?;
    assert!(registry.list().is_empty());
    Ok(())
}

#[tokio::test]
async fn older_resource_only_server_does_not_receive_tool_or_prompt_requests() -> Result<()> {
    let server = Server::connect(&config("resources")).await?;
    assert_eq!(server.protocol_version(), "2024-11-05");
    assert!(server.supports("resources") && !server.supports("tools"));
    server.shutdown().await?;
    let (mut kernel, registry) = mount("resources").await?;
    registry.permit([READ, SECOND, PROMPT].map(str::to_string));
    assert_eq!(registry.list().len(), 1);
    call(&registry, READ, json!({"uri":"local://first"})).await?;
    kernel.shutdown().await
}

#[tokio::test]
async fn rejects_unknown_protocol_bad_capabilities_cursor_loops_and_reserved_names() {
    for (mode, expected) in [
        ("unknown", "unsupported MCP version"),
        ("malformed", "invalid MCP tools capability"),
        ("repeated", "repeated MCP cursor"),
        ("reserved", "reserved MCP tool name"),
    ] {
        let err = mount(mode).await.err().expect("fixture should fail");
        assert!(format!("{err:#}").contains(expected), "{err:#}");
    }
}

#[tokio::test]
async fn refuses_mismatched_resource_contents() -> Result<()> {
    let (mut kernel, registry) = mount("mismatch").await?;
    registry.permit([READ.to_owned()]);
    let err = call(&registry, READ, json!({"uri":"local://first"}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unexpected resource"));
    kernel.shutdown().await
}

#[tokio::test]
async fn cancelled_or_desynchronized_transport_cannot_be_reused() -> Result<()> {
    for mode in ["stall", "wrong_id"] {
        let (mut kernel, registry) = mount(mode).await?;
        registry.permit([SECOND.to_owned()]);
        let err = registry
            .invoke(SECOND, json!({}), Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(err.to_string().contains(if mode == "stall" {
            "timeout"
        } else {
            "response id"
        }));
        assert!(
            call(&registry, SECOND, json!({}))
                .await
                .unwrap_err()
                .to_string()
                .contains("server closed")
        );
        kernel.shutdown().await?;
    }
    Ok(())
}
