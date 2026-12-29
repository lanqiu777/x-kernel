//! Explicit parent contexts prevent thread-local span leaks across await points.
use super::{SIGNALS, logs, tracer};
use log::Level;
use opentelemetry::{
    Context, KeyValue,
    trace::{Span as _, SpanKind, Status, TraceContextExt, Tracer},
};
use opentelemetry_sdk::trace::Span;
use std::time::Instant;

/// Root context for one execution. Clone this handle for concurrent workers.
#[derive(Clone)]
pub struct Run(pub(super) Context, pub(super) super::steps::Steps);

impl Default for Run {
    fn default() -> Self {
        Self::new()
    }
}

impl Run {
    /// Start a trace. IDs are generated even when network export is disabled.
    pub fn new() -> Self {
        let span = tracer()
            .span_builder("invoke_agent x-kernel")
            .with_kind(SpanKind::Internal)
            .with_attributes([
                KeyValue::new("gen_ai.operation.name", "invoke_agent"),
                KeyValue::new("gen_ai.agent.name", "x-kernel"),
            ])
            .start_with_context(tracer(), &Context::new());
        Self(Context::new().with_span(span), Default::default())
    }

    /// Lowercase W3C trace ID shared by all calls in this execution.
    pub fn trace_id(&self) -> String {
        self.0.span().span_context().trace_id().to_string()
    }

    /// Start an actual model request. Pass the provider discriminator and
    /// model identifier only, never the endpoint URL or a serialized request.
    pub fn model(
        &self,
        agent: u64,
        turn: u64,
        round: usize,
        provider: &str,
        model: &str,
        stream: bool,
    ) -> Call {
        let provider = match provider {
            "google" | "gemini" => "gcp.gemini",
            name => identifier(name),
        };
        let model = identifier(model);
        let attrs = vec![
            KeyValue::new("gen_ai.operation.name", "chat"),
            KeyValue::new("gen_ai.provider.name", provider.to_owned()),
            KeyValue::new("gen_ai.request.model", model.to_owned()),
            KeyValue::new("gen_ai.request.stream", stream),
        ];
        self.start(
            (agent, turn, round),
            format!("chat {model}"),
            SpanKind::Client,
            attrs,
        )
    }

    /// Start a tool call with a registered name. No arguments or results.
    pub fn tool(&self, agent: u64, turn: u64, round: usize, name: &str) -> Call {
        let name = identifier(name);
        let attrs = vec![
            KeyValue::new("gen_ai.operation.name", "execute_tool"),
            KeyValue::new("gen_ai.tool.name", name.to_owned()),
        ];
        self.start(
            (agent, turn, round),
            format!("execute_tool {name}"),
            SpanKind::Internal,
            attrs,
        )
    }

    fn start(
        &self,
        (agent, turn, round): (u64, u64, usize),
        name: String,
        kind: SpanKind,
        attrs: Vec<KeyValue>,
    ) -> Call {
        let model = kind == SpanKind::Client;
        let positions = [
            KeyValue::new("gen_ai.agent.id", agent.to_string()),
            KeyValue::new("x_kernel.turn", turn as i64),
            KeyValue::new("x_kernel.round", round as i64),
        ];
        let span = tracer()
            .span_builder(name)
            .with_kind(kind)
            .with_attributes(attrs.iter().cloned().chain(positions))
            .start_with_context(tracer(), &self.parent(agent, turn));
        Call {
            span,
            attrs,
            model,
            started: Instant::now(),
            finished: false,
        }
    }
}

fn identifier(value: &str) -> &str {
    if (1..=128).contains(&value.len())
        && !value.starts_with("sk-")
        && !value.contains("//")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
    {
        value
    } else {
        "unknown"
    }
}

/// An outstanding operation. Dropping it without [Call::finish] records a
/// cancellation. Only actual requests should be counted, not journal replays.
#[must_use]
pub struct Call {
    span: Span,
    attrs: Vec<KeyValue>,
    model: bool,
    started: Instant,
    finished: bool,
}

impl Call {
    /// Lowercase W3C trace identifier.
    pub fn trace_id(&self) -> String {
        self.span.span_context().trace_id().to_string()
    }
    /// Lowercase W3C span identifier, unique within this run.
    pub fn span_id(&self) -> String {
        self.span.span_context().span_id().to_string()
    }

    /// Record a terminal result. Unknown token counts stay absent.
    pub fn finish(mut self, success: bool, input: Option<u64>, output: Option<u64>) {
        self.complete(if success { None } else { Some("failed") }, input, output);
    }

    fn complete(&mut self, error: Option<&'static str>, input: Option<u64>, output: Option<u64>) {
        self.finished = true;
        let elapsed = self.started.elapsed().as_secs_f64();
        if let Some(error) = error {
            self.span.set_status(Status::error(error));
            let attr = KeyValue::new("error.type", error);
            self.span.set_attribute(attr.clone());
            self.attrs.push(attr);
        }
        let remote = SIGNALS.get().and_then(|s| s.remote.as_ref());
        if let Some(remote) = remote {
            let histogram = if self.model {
                &remote.latency
            } else {
                &remote.tool_latency
            };
            histogram.record(elapsed, &self.attrs);
        }
        if self.model {
            for (kind, amount) in [("input", input), ("output", output)] {
                let Some(amount) = amount else { continue };
                self.span.set_attribute(KeyValue::new(
                    format!("gen_ai.usage.{kind}_tokens"),
                    i64::try_from(amount).unwrap_or(i64::MAX),
                ));
                if let Some(remote) = remote {
                    self.attrs.push(KeyValue::new("gen_ai.token.type", kind));
                    remote.tokens.record(amount, &self.attrs);
                    self.attrs.pop();
                }
            }
        }
        let (level, name) = match (self.model, error) {
            (true, None) => (Level::Info, "model.completed"),
            (false, None) => (Level::Info, "tool.completed"),
            (_, Some("cancelled")) => (Level::Warn, "operation.cancelled"),
            (true, _) => (Level::Error, "model.failed"),
            (false, _) => (Level::Error, "tool.failed"),
        };
        logs::emit(level, name, Some(self.span.span_context()), elapsed);
        self.span.end();
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if !self.finished {
            self.complete(Some("cancelled"), None, None);
        }
    }
}
