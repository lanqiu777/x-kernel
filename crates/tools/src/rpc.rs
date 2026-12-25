//! MCP stdio subset for trusted, explicitly configured child processes.
//! A cancelled exchange drops the transport so a late response can never be
//! attributed to a later request.
use crate::{Registry, Spec, Tool};
use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};
use x_kernel::{Context, Manifest, Plugin};

const VERSION: &str = "2025-06-18";
const MAX: u64 = 1024 * 1024;
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub name: String,
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
}
struct Transport {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    seq: u64,
}
impl Transport {
    async fn send(&mut self, v: Value) -> Result<()> {
        let mut data = serde_json::to_vec(&v)?;
        ensure!(data.len() < MAX as usize, "RPC request too large");
        data.push(b'\n');
        self.input.write_all(&data).await?;
        self.input.flush().await?;
        Ok(())
    }
    async fn exchange(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        self.send(json!({"jsonrpc":"2.0","method":method,"id":self.seq,"params":params}))
            .await?;
        loop {
            let mut buf = vec![];
            (&mut self.output)
                .take(MAX)
                .read_until(b'\n', &mut buf)
                .await?;
            ensure!(
                buf.last() == Some(&b'\n'),
                "oversize or truncated RPC frame"
            );
            let v: Value = serde_json::from_slice(&buf)?;
            ensure!(v["jsonrpc"] == "2.0", "invalid RPC version");
            if v.get("method").is_some() && v.get("id").is_none() {
                continue;
            }
            ensure!(
                v["id"] == self.seq && v.get("method").is_none(),
                "invalid RPC response id"
            );
            ensure!(v.get("error").is_none(), "RPC error calling {method}");
            return v.get("result").cloned().context("missing RPC result");
        }
    }
}

pub struct Server(Mutex<Option<Transport>>);
impl Server {
    pub async fn connect(config: &ServerConfig) -> Result<Arc<Self>> {
        ensure!(
            config.executable.is_absolute(),
            "use absolute executable path"
        );
        let mut child = Command::new(&config.executable)
            .args(&config.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut t = Transport {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            seq: 0,
        };
        let hello = json!({
            "protocolVersion": VERSION,
            "capabilities": {},
            "clientInfo": {"name": "x-kernel", "version": env!("CARGO_PKG_VERSION")}
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            let response = t.exchange("initialize", hello).await?;
            ensure!(
                response["protocolVersion"] == VERSION
                    && response["capabilities"]["tools"].is_object(),
                "incompatible MCP server"
            );
            t.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
                .await
        })
        .await??;
        Ok(Arc::new(Self(Mutex::new(Some(t)))))
    }
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let mut slot = self.0.lock().await;
        let mut t = slot.take().context("server closed")?;
        let result =
            tokio::time::timeout(Duration::from_secs(30), t.exchange(method, params)).await??;
        *slot = Some(t);
        Ok(result)
    }
    async fn list(&self) -> Result<Vec<Spec>> {
        let mut tools = vec![];
        let mut params = json!({});
        for _ in 0..32 {
            let value = self.request("tools/list", params).await?;
            tools.extend(serde_json::from_value::<Vec<Spec>>(value["tools"].clone())?);
            match value["nextCursor"].as_str() {
                Some(cursor) => params = json!({"cursor":cursor}),
                None => return Ok(tools),
            }
        }
        anyhow::bail!("too many tool pages")
    }
    async fn shutdown(&self) -> Result<()> {
        if let Some(mut t) = self.0.lock().await.take() {
            drop(t.input);
            if tokio::time::timeout(Duration::from_secs(2), t.child.wait())
                .await
                .is_err()
            {
                t.child.kill().await?;
            }
        }
        Ok(())
    }
}
struct Remote {
    server: Arc<Server>,
    name: String,
}
#[async_trait]
impl Tool for Remote {
    async fn call(&self, input: Value) -> Result<Value> {
        let value = self
            .server
            .request("tools/call", json!({"name":self.name,"arguments":input}))
            .await?;
        ensure!(value["isError"] != true, "remote tool failed");
        Ok(value)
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
        for mut spec in server.list().await? {
            let name = spec.name.clone();
            spec.name = format!("{}__{}", self.name, name);
            registry.register(
                ctx.scope(),
                spec,
                Arc::new(Remote {
                    server: server.clone(),
                    name,
                }),
            )?;
        }
        Ok(())
    }
}
