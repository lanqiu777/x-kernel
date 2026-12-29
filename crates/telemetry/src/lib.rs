//! Opt-in telemetry for the command-line hosts.
//!
//! A [Run] creates a fresh trace for one execution. Each [Call] is an explicit
//! child, including when several agents issue calls on different Tokio threads.
//! Libraries can construct these records without installing a process logger.
//! Only a binary should call [init], once, and retain its guard until exit.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod export;
mod logs;
mod metrics;
mod spans;
mod steps;

use anyhow::{Context, Result};
use log::LevelFilter;
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::{
    logs::{SdkLogger, SdkLoggerProvider},
    metrics::SdkMeterProvider,
    trace::{SdkTracer, SdkTracerProvider},
};
pub use spans::{Call, Run};
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

/// GenAI semantic conventions used by all three OTLP signal scopes.
pub const GENAI_SCHEMA: &str = "https://opentelemetry.io/schemas/semconv-genai-dev/0.1.0-dev";
fn scope() -> opentelemetry::InstrumentationScope {
    opentelemetry::InstrumentationScope::builder("x-kernel")
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_schema_url(GENAI_SCHEMA)
        .build()
}
static SIGNALS: OnceLock<Signals> = OnceLock::new();
static LOCAL: LazyLock<SdkTracer> = LazyLock::new(|| {
    SdkTracerProvider::builder()
        .build()
        .tracer_with_scope(scope())
});

struct Signals {
    console: LevelFilter,
    remote: Option<Remote>,
}

struct Remote {
    trace: SdkTracerProvider,
    logs: SdkLoggerProvider,
    metrics: SdkMeterProvider,
    tracer: SdkTracer,
    logger: SdkLogger,
    instruments: metrics::Instruments,
}

fn tracer() -> &'static SdkTracer {
    SIGNALS
        .get()
        .and_then(|s| s.remote.as_ref())
        .map(|r| &r.tracer)
        .unwrap_or_else(|| &LOCAL)
}

/// Flushes all signal providers at process exit. Drop only after the last run.
#[must_use = "keep the telemetry guard alive for the lifetime of the binary"]
pub struct Guard(Option<&'static Remote>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(remote) = self.0 {
            let timeout = Duration::from_secs(3);
            let _ = remote.trace.shutdown_with_timeout(timeout);
            let _ = remote.logs.shutdown_with_timeout(timeout);
            let _ = remote.metrics.shutdown_with_timeout(timeout);
        }
    }
}

/// Enable OTLP/HTTP JSON via `X_KERNEL_OTLP_ENDPOINT` and JSON stderr via
/// `X_KERNEL_LOG`. With neither configured, leave the process logger untouched.
///
/// # Errors
/// Invalid configuration or a previously installed logger is reported at startup.
pub fn init(service: &'static str) -> Result<Guard> {
    let console = std::env::var("X_KERNEL_LOG")
        .unwrap_or_else(|_| "off".into())
        .parse::<LevelFilter>()
        .context("invalid X_KERNEL_LOG level")?;
    let endpoint = std::env::var("X_KERNEL_OTLP_ENDPOINT").unwrap_or_default();
    if endpoint.is_empty() && console == LevelFilter::Off {
        return Ok(Guard(None));
    }
    let remote = if endpoint.is_empty() {
        None
    } else {
        Some(export::build(service, &endpoint)?)
    };
    let level = if remote.is_some() {
        console.max(LevelFilter::Info)
    } else {
        console
    };
    log::set_logger(&logs::Facade).context("application logger already installed")?;
    let signals = SIGNALS.get_or_init(|| Signals { console, remote });
    log::set_max_level(level);
    Ok(Guard(signals.remote.as_ref()))
}
