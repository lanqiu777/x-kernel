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
pub struct Run {
    pub(super) root: Context,
    pub(super) steps: super::steps::Steps,
    ended: std::sync::Arc<std::sync::OnceLock<()>>,
    started: Instant,
}

impl Default for Run {
    fn default() -> Self {
        Self::new()
    }
}

impl Run {
    /// Start a trace. IDs are generated even when network export is disabled.
    pub fn new() -> Self {
        let span = tracer()
            .span_builder("invoke_workflow")
            .with_kind(SpanKind::Internal)
            .with_attributes([KeyValue::new("gen_ai.operation.name", "invoke_workflow")])
            .start_with_context(tracer(), &Context::new());
        Self {
            root: Context::new().with_span(span),
            steps: Default::default(),
            ended: Default::default(),
            started: Instant::now(),
        }
    }

    /// End this workflow once across all handles. Pass only a stable error
    /// class. Calls made by nested agents count against their own steps.
    pub fn finish_workflow(&self, error: Option<&'static str>) {
        if self.ended.set(()).is_err() {
            return;
        }
        let span = self.root.span();
        let mut attrs = vec![KeyValue::new("gen_ai.operation.name", "invoke_workflow")];
        if let Some(category) = error {
            span.set_status(Status::error(category));
            let attr = KeyValue::new("error.type", category);
            span.set_attribute(attr.clone());
            attrs.push(attr);
            logs::exception(
                "gen_ai.invoke_agent.exception",
                span.span_context(),
                category,
            );
        }
        if let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) {
            remote
                .instruments
                .agent
                .record(self.started.elapsed().as_secs_f64(), &attrs);
        }
        span.end();
    }

    /// Lowercase W3C trace ID shared by all calls in this execution.
    pub fn trace_id(&self) -> String {
        self.root.span().span_context().trace_id().to_string()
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
        let op = if matches!(provider, "google" | "gemini") {
            "generate_content"
        } else {
            "chat"
        };
        let provider = match provider {
            "google" | "gemini" => "gcp.gemini",
            name => identifier(name),
        };
        let model = identifier(model);
        let attrs = vec![
            KeyValue::new("gen_ai.operation.name", op),
            KeyValue::new("gen_ai.provider.name", provider.to_owned()),
            KeyValue::new("gen_ai.request.model", model.to_owned()),
            KeyValue::new("gen_ai.request.stream", stream),
        ];
        self.start(
            (agent, turn, round),
            format!("{op} {model}"),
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
            KeyValue::new("gen_ai.tool.type", "function"),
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
            KeyValue::new("x_kernel.agent.id", agent.to_string()),
            KeyValue::new("x_kernel.turn", turn as i64),
            KeyValue::new("x_kernel.round", round as i64),
        ];
        let span = tracer()
            .span_builder(name)
            .with_kind(kind)
            .with_attributes(attrs.iter().cloned().chain(positions))
            .start_with_context(tracer(), &self.parent(agent, turn, model));
        Call {
            span,
            attrs,
            model,
            started: Instant::now(),
            finished: false,
            extra: vec![],
            last_chunk: None,
            breakdown: [None; 3],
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
    extra: Vec<KeyValue>,
    last_chunk: Option<Instant>,
    breakdown: [Option<u64>; 3],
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

    /// Bind the provider call ID on tool spans only. Never promote IDs to metric labels.
    pub fn with_call_id(mut self, id: &str) -> Self {
        if !self.model && !id.is_empty() && identifier(id) != "unknown" {
            self.span
                .set_attribute(KeyValue::new("gen_ai.tool.call.id", id.to_owned()));
        }
        self
    }

    /// Record an actual nonempty output event, before presentation filtering.
    pub fn chunk(&mut self) {
        let now = Instant::now();
        let previous = self.last_chunk.replace(now);
        let seconds = now
            .duration_since(previous.unwrap_or(self.started))
            .as_secs_f64();
        if previous.is_none() {
            self.extra.push(KeyValue::new(
                "gen_ai.response.time_to_first_chunk",
                seconds,
            ));
        }
        if let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) {
            let histogram = if previous.is_none() {
                &remote.instruments.first
            } else {
                &remote.instruments.interval
            };
            histogram.record(seconds, &self.attrs);
        }
    }

    /// Attach provider-reported token subsets, plus a local estimate in micro-USD.
    /// Subsets are already included in input/output and never added to them here.
    pub fn breakdown(
        &mut self,
        read: Option<u64>,
        write: Option<u64>,
        reasoning: Option<u64>,
        cost: Option<u64>,
    ) {
        self.breakdown = [read, write, reasoning];
        if let Some(value) = cost.and_then(|v| i64::try_from(v).ok()) {
            self.span
                .set_attribute(KeyValue::new("x_kernel.cost_microusd", value));
        }
    }

    /// Record bounded request and response identifiers and the output token cap.
    pub fn metadata(&mut self, max: Option<u32>, effort: Option<&str>, response_id: Option<&str>) {
        if let Some(n) = max {
            self.extra
                .push(KeyValue::new("gen_ai.request.max_tokens", i64::from(n)));
        }
        for (key, value) in [
            ("gen_ai.request.reasoning.level", effort),
            ("gen_ai.response.id", response_id),
        ] {
            if let Some(v) = value
                && identifier(v) != "unknown"
            {
                self.extra.push(KeyValue::new(key, v.to_owned()));
            }
        }
    }

    /// Finish with a bounded error category, without capturing the raw diagnostic.
    pub fn outcome(mut self, error: Option<&'static str>, input: Option<u64>, output: Option<u64>) {
        self.complete(error, input, output)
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
                &remote.instruments.inference
            } else {
                &remote.instruments.tool
            };
            histogram.record(elapsed, &self.attrs);
        }
        if self.model {
            let [read, write, reasoning] = self.breakdown;
            let counts = [input, output, read, write, reasoning];
            let keys = [
                "gen_ai.usage.input_tokens",
                "gen_ai.usage.output_tokens",
                "gen_ai.usage.cache_read.input_tokens",
                "gen_ai.usage.cache_write.input_tokens",
                "gen_ai.usage.reasoning.output_tokens",
            ];
            for (key, count) in keys.into_iter().zip(counts) {
                if let Some(n) = count.and_then(|n| i64::try_from(n).ok()) {
                    self.extra.push(KeyValue::new(key, n));
                }
            }
            if let Some(remote) = remote {
                remote.instruments.tokens(counts, &self.attrs);
            }
            self.span.set_attributes(self.extra.iter().cloned());
            self.extra.append(&mut self.attrs);
            logs::inference(self.span.span_context(), &self.extra);
        }
        if let Some(category) = error {
            logs::exception(
                if self.model {
                    "gen_ai.client.inference.exception"
                } else {
                    "gen_ai.execute_tool.exception"
                },
                self.span.span_context(),
                category,
            );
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
