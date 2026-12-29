//! Real OTLP/HTTP loopback collector. The process logger and environment are
//! isolated in a child so other tests can run concurrently without mutation.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use x_telemetry::Run;

#[test]
fn offline_ids_have_explicit_parents() {
    let run = Run::new();
    let other = Run::new();
    let a = run.model(1, 0, 0, "deepseek", "model", true);
    let b = run.clone().tool(2, 1, 1, "lookup");
    assert_eq!(run.trace_id(), a.trace_id());
    assert_eq!(a.trace_id(), b.trace_id());
    assert_ne!(a.span_id(), b.span_id());
    assert_ne!(run.trace_id(), other.trace_id());
    assert_ne!(a.trace_id(), "0".repeat(32));
    assert_ne!(a.span_id(), "0".repeat(16));
}

fn receive(mut socket: TcpStream) -> Result<(String, Value)> {
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut stream = BufReader::new(&socket);
    let mut request = String::new();
    stream.read_line(&mut request)?;
    let path = request
        .split_whitespace()
        .nth(1)
        .context("path")?
        .to_string();
    let mut length = 0;
    let mut json = false;
    for line in stream.by_ref().lines() {
        let header = line?.to_lowercase();
        assert!(!header.contains("private-header"));
        if header.is_empty() {
            break;
        }
        if let Some(n) = header.strip_prefix("content-length: ") {
            length = n.parse()?;
        }
        if header == "content-type: application/json" {
            json = true;
        }
    }
    assert!(json);
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}")?;
    let data: Value = serde_json::from_slice(&body)?;
    Ok((path, data))
}

#[test]
fn batch_flush_correlates_three_signals() -> Result<()> {
    if std::env::var_os("X_TELEMETRY_TEST_CHILD").is_some() {
        let _guard = x_telemetry::init("collector-test")?;
        let run = Run::new();
        let mut call = run.model(1, 2, 3, "openai", "model-v2", true);
        call.chunk();
        call.chunk();
        call.breakdown(Some(4), Some(5), Some(6), Some(30));
        call.metadata(Some(128), Some("high"), Some("response-123"));
        log::info!(target:"x_kernel","session.started");
        log::warn!(target:"other","private.marker");
        log::info!(target:"x_kernel","prompt: private-marker");
        call.finish(true, Some(23), Some(7));
        run.tool(3, 4, 5, "read_file")
            .with_call_id("call-123")
            .finish(false, None, None);
        drop(run.model(2, 0, 0, "compatible", "https://private-marker", false));
        return Ok(());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let finished = Arc::new(AtomicBool::new(false));
    let done = finished.clone();
    let collector = thread::spawn(move || -> Result<Vec<_>> {
        let mut items = vec![];
        while !done.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((s, _)) => items.push(receive(s)?),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(items)
    });
    let mut cmd = Command::new(std::env::current_exe()?);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("OTEL_") {
            cmd.env_remove(key);
        }
    }
    let output = cmd
        .args([
            "--exact",
            "batch_flush_correlates_three_signals",
            "--nocapture",
        ])
        .env("X_TELEMETRY_TEST_CHILD", "1")
        .env("X_KERNEL_LOG", "info")
        .env("OTEL_EXPORTER_OTLP_HEADERS", "authorization=private-header")
        .env(
            "X_KERNEL_OTLP_ENDPOINT",
            format!("http://{address}/prefix/"),
        )
        .output()?;
    finished.store(true, Ordering::Release);
    let requests = collector.join().unwrap()?;
    let stderr = String::from_utf8(output.stderr)?;
    assert!(output.status.success(), "{stderr}");
    assert!(!stderr.contains("private"));
    let record = stderr
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| row["event"] == "model.completed")
        .context("missing local record")?;
    let body = |name: &str| -> String {
        let value = requests
            .iter()
            .filter(|(p, _)| p == name)
            .map(|(_, v)| v.to_string())
            .collect::<String>();
        assert!(value.contains("collector-test"), "missing {name}: {value}");
        assert!(!value.contains("private"));
        value
    };
    let spans = body("/prefix/v1/traces");
    let metrics = body("/prefix/v1/metrics");
    let logs = body("/prefix/v1/logs");
    for id in ["trace_id", "span_id"] {
        let key = record[id].as_str().unwrap();
        assert!(spans.contains(key) && logs.contains(key));
        assert!(!metrics.contains(key));
    }
    for marker in [
        "invoke_workflow",
        "chat model-v2",
        "execute_tool read_file",
        "gen_ai.usage.input_tokens",
        "gen_ai.usage.cache_read.input_tokens",
        "gen_ai.usage.cache_write.input_tokens",
        "gen_ai.usage.reasoning.output_tokens",
        "gen_ai.request.max_tokens",
        "gen_ai.response.time_to_first_chunk",
        "response-123",
        "call-123",
        "error.type",
        "cancelled",
    ] {
        assert!(spans.contains(marker), "missing {marker}");
    }
    for marker in [
        "gen_ai.client.inference.duration",
        "gen_ai.client.inference.usage.input_tokens",
        "gen_ai.execute_tool.duration",
    ] {
        assert!(metrics.contains(marker), "missing {marker}");
    }
    let find_metric = |name: &str| {
        requests
            .iter()
            .filter(|(path, _)| path.ends_with("/metrics"))
            .flat_map(|(_, v)| {
                v["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
                    .as_array()
                    .unwrap()
            })
            .find(|metric| metric["name"] == name)
            .cloned()
            .expect("missing metric")
    };
    for (suffix, n) in [
        ("input_tokens", 23),
        ("output_tokens", 7),
        ("cache_read.input_tokens", 4),
        ("cache_write.input_tokens", 5),
        ("reasoning.output_tokens", 6),
    ] {
        let metric = find_metric(&format!("gen_ai.client.inference.usage.{suffix}"));
        assert_eq!(metric["unit"], "{token}");
        assert_eq!(metric["sum"]["isMonotonic"], true);
        let point = &metric["sum"]["dataPoints"][0];
        assert_eq!(point["asInt"], n.to_string());
        assert_eq!(
            point.to_string().contains("gen_ai.token.modality"),
            !suffix.starts_with("reasoning.")
        );
        if !suffix.contains('.') {
            let dist = find_metric(&format!("gen_ai.client.inference.operation.{suffix}"));
            assert_eq!(dist["histogram"]["dataPoints"][0]["sum"], f64::from(n));
        }
    }
    for marker in [
        "gen_ai.execute_tool.exception",
        "gen_ai.client.inference.exception",
        "gen_ai.client.inference.operation.details",
        "session.started",
        "model.completed",
        "tool.failed",
        "operation.cancelled",
    ] {
        assert!(logs.contains(marker), "missing {marker}");
    }
    Ok(())
}
