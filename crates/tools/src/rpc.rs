//! MCP stdio client for trusted, explicitly configured child processes.
mod catalog;
mod transport;

use crate::Registry;
use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::timeout};
use transport::{Transport, result};
use x_kernel::{Context, Manifest, Plugin};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const FEATURES: [&str; 3] = ["tools", "resources", "prompts"];

/// Plugin configuration for a trusted local MCP server over standard I/O.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Prefix applied to all exported tool names to avoid collisions.
    pub name: String,
    /// Absolute path to the trusted executable. The child has a cleared environment.
    pub executable: PathBuf,
    /// Literal process arguments provided by the host.
    #[serde(default)]
    pub args: Vec<String>,
}

/// Initialized MCP connection with at most one request in flight.
pub struct Server {
    transport: Mutex<Option<Transport>>,
    version: String,
    features: HashSet<&'static str>,
}
impl Server {
    /// Start the configured process and negotiate protocol version and features.
    /// Direct callers should call [Server::shutdown] when finished. The plugin
    /// implementation registers this cleanup with the owning scope.
    pub async fn connect(config: &ServerConfig) -> Result<Arc<Self>> {
        ensure!(
            !config.name.is_empty()
                && !config.name.contains("__")
                && !config.name.ends_with('_')
                && config
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "invalid MCP server name"
        );
        let mut t = Transport::spawn(config)?;
        let hello = json!({
            "protocolVersion": VERSIONS[0],
            "capabilities": {},
            "clientInfo": {"name": "x-kernel", "version": env!("CARGO_PKG_VERSION")}
        });
        timeout(Duration::from_secs(10), async {
            let response = result(t.exchange("initialize", hello).await?, "initialize")?;
            let version = response["protocolVersion"]
                .as_str()
                .context("missing MCP version")?;
            ensure!(VERSIONS.contains(&version), "unsupported MCP version");
            let caps = response["capabilities"]
                .as_object()
                .context("missing MCP capabilities")?;
            let mut features = HashSet::new();
            for feature in FEATURES {
                if let Some(declaration) = caps.get(feature) {
                    ensure!(declaration.is_object(), "invalid MCP {feature} capability");
                    features.insert(feature);
                }
            }
            t.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
                .await?;
            Ok(Arc::new(Self {
                transport: Mutex::new(Some(t)),
                version: version.to_owned(),
                features,
            }))
        })
        .await?
    }
    /// Protocol version selected by the initialization handshake.
    pub fn protocol_version(&self) -> &str {
        &self.version
    }
    /// Check negotiated support for tools, resources or prompts.
    pub fn supports(&self, feature: &str) -> bool {
        self.features.contains(feature)
    }
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let mut slot = self.transport.lock().await;
        let mut t = slot.take().context("server closed")?;
        let frame = timeout(Duration::from_secs(30), t.exchange(method, params)).await??;
        *slot = Some(t);
        result(frame, method)
    }
    async fn list<T: DeserializeOwned>(&self, feature: &str) -> Result<Vec<T>> {
        let mut entries = vec![];
        if !self.supports(feature) {
            return Ok(entries);
        }
        let mut params = json!({});
        let mut cursors = HashSet::new();
        let method = format!("{feature}/list");
        for _ in 0..32 {
            let mut value = self.request(&method, params).await?;
            let page = value
                .get_mut(feature)
                .context("missing MCP entries")?
                .take();
            entries.extend(serde_json::from_value::<Vec<T>>(page)?);
            let Some(next) = value.get("nextCursor") else {
                return Ok(entries);
            };
            let cursor = next.as_str().context("invalid MCP cursor")?;
            ensure!(cursors.insert(cursor.to_owned()), "repeated MCP cursor");
            params = json!({"cursor":cursor});
        }
        anyhow::bail!("too many MCP {feature} pages")
    }
    /// Close the transport once. Subsequent calls to shutdown are harmless.
    pub async fn shutdown(&self) -> Result<()> {
        if let Some(t) = self.transport.lock().await.take() {
            t.shutdown().await?;
        }
        Ok(())
    }
}

#[async_trait]
impl Plugin for ServerConfig {
    fn manifest(&self) -> Manifest {
        Manifest::new(format!("mcp-{}", self.name)).requires::<Registry>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let registry = ctx.require::<Registry>()?;
        let server = Server::connect(self).await?;
        let teardown = server.clone();
        ctx.scope()
            .defer(move || async move { teardown.shutdown().await })?;
        for (mut spec, tool) in server.catalog().await? {
            spec.name = format!("{}__{}", self.name, spec.name);
            registry.register(ctx.scope(), spec, tool)?;
        }
        Ok(())
    }
}
