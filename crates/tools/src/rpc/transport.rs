//! One in-flight request per stdio stream. A cancelled exchange drops the
//! transport so that a late response cannot be attributed to a later request.
use super::ServerConfig;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

const MAX: u64 = 1024 * 1024;

pub(super) struct Transport {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    seq: u64,
}

impl Transport {
    pub fn spawn(config: &ServerConfig) -> Result<Self> {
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
        Ok(Self {
            input: child.stdin.take().context("missing child stdin")?,
            output: BufReader::new(child.stdout.take().context("missing child stdout")?),
            child,
            seq: 0,
        })
    }

    pub async fn send(&mut self, v: Value) -> Result<()> {
        let mut data = serde_json::to_vec(&v)?;
        ensure!(data.len() < MAX as usize, "RPC request too large");
        data.push(b'\n');
        self.input.write_all(&data).await?;
        self.input.flush().await?;
        Ok(())
    }

    pub async fn exchange(&mut self, method: &str, params: Value) -> Result<Value> {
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
            if let Some(inbound) = v.get("method") {
                ensure!(
                    inbound.is_string() && v.get("result").is_none() && v.get("error").is_none(),
                    "invalid RPC request"
                );
                if let Some(id) = v.get("id") {
                    ensure!(
                        id.is_string() || id.is_i64() || id.is_u64(),
                        "invalid RPC request id"
                    );
                    let reply = if inbound == "ping" {
                        json!({"jsonrpc":"2.0","id":id,"result":{}})
                    } else {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                    };
                    self.send(reply).await?;
                }
                continue;
            }
            ensure!(v["id"] == self.seq, "invalid RPC response id");
            ensure!(
                v.get("result").is_some() ^ v.get("error").is_some(),
                "invalid RPC response"
            );
            if let Some(error) = v.get("error") {
                ensure!(
                    error["code"].is_i64() && error["message"].is_string(),
                    "invalid RPC error"
                );
            }
            return Ok(v);
        }
    }

    pub async fn shutdown(mut self) -> Result<()> {
        drop(self.input);
        match tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await {
            Ok(outcome) => {
                outcome?;
            }
            Err(_) => self.child.kill().await?,
        }
        Ok(())
    }
}

/// Application errors are valid responses and leave the stream synchronized.
/// Keep remote error details out of local errors.
pub(super) fn result(mut frame: Value, method: &str) -> Result<Value> {
    if let Some(error) = frame.get("error") {
        anyhow::bail!("RPC error {} calling {method}", error["code"]);
    }
    Ok(frame["result"].take())
}
