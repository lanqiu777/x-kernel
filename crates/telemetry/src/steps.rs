//! A dispatch owns one span, shared explicitly across Tokio tasks. Incoming
//! deliveries use links because a join can have more than one predecessor.
use super::{Run, SIGNALS, tracer};
use opentelemetry::{
    Context, KeyValue,
    trace::{Link, SpanContext, SpanId, Status, TraceContextExt, TraceFlags, TraceId, Tracer},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct Step {
    ctx: Context,
    start: std::time::Instant,
    calls: [u64; 2],
}
type Active = HashMap<(u64, u64), Step>;

fn member_kind(agent: u64) -> &'static str {
    if agent == 1 { "root" } else { "worker" }
}
#[derive(Clone, Default)]
pub(super) struct Steps(Arc<Mutex<Active>>);

impl Run {
    pub(super) fn parent(&self, agent: u64, turn: u64, model: bool) -> Context {
        let mut active = self.steps.0.lock().unwrap();
        if let Some(step) = active.get_mut(&(agent, turn)) {
            step.calls[usize::from(!model)] += 1;
            step.ctx.clone()
        } else {
            self.root.clone()
        }
    }

    /// Start an agent dispatch. Each link is the trace and span ID of a
    /// preceding dispatch, including deliveries from a previous execution.
    pub fn dispatch(&self, agent: u64, turn: u64, causes: &[(String, String)]) -> String {
        let links = causes
            .iter()
            .filter_map(|(trace, span)| {
                let ctx = SpanContext::new(
                    TraceId::from_hex(trace).ok()?,
                    SpanId::from_hex(span).ok()?,
                    TraceFlags::SAMPLED,
                    false,
                    Default::default(),
                );
                ctx.is_valid().then(|| Link::with_context(ctx))
            })
            .collect();
        let span = tracer()
            .span_builder("invoke_agent")
            .with_attributes([
                KeyValue::new("gen_ai.operation.name", "invoke_agent"),
                KeyValue::new("x_kernel.member.kind", member_kind(agent)),
                KeyValue::new("x_kernel.agent.id", agent.to_string()),
                KeyValue::new("x_kernel.turn", turn as i64),
            ])
            .with_links(links)
            .start_with_context(tracer(), &self.root);
        let ctx = Context::new().with_span(span);
        let id = ctx.span().span_context().span_id().to_string();
        self.steps.0.lock().unwrap().insert(
            (agent, turn),
            Step {
                ctx,
                start: std::time::Instant::now(),
                calls: [0, 0],
            },
        );
        id
    }

    /// Add a scheduler event to the active step or run and return its span ID.
    /// Pass only fixed event labels. Settle once when the driver completes.
    pub fn decision(
        &self,
        agent: u64,
        turn: u64,
        kind: &'static str,
        inbox: usize,
        settle: bool,
        failed: bool,
    ) -> String {
        let context = if settle {
            self.steps.0.lock().unwrap().remove(&(agent, turn))
        } else {
            self.steps.0.lock().unwrap().get(&(agent, turn)).cloned()
        };
        let span = context.as_ref().map_or(&self.root, |step| &step.ctx).span();
        let label = KeyValue::new("x_kernel.decision", kind);
        span.add_event(
            "scheduler.decision",
            vec![
                label.clone(),
                KeyValue::new("x_kernel.agent.id", agent.to_string()),
                KeyValue::new("x_kernel.inbox", inbox as i64),
            ],
        );
        if let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) {
            remote.instruments.decisions.add(1, &[label]);
            remote.instruments.inbox.record(inbox as u64, &[]);
        }
        if settle && let Some(step) = context.as_ref() {
            if let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) {
                let mut attrs = vec![
                    KeyValue::new("gen_ai.operation.name", "invoke_agent"),
                    KeyValue::new("x_kernel.member.kind", member_kind(agent)),
                ];
                for (i, n) in step.calls.into_iter().enumerate() {
                    remote.instruments.calls[i].record(n, &attrs);
                }
                if failed {
                    attrs.push(KeyValue::new("error.type", kind));
                }
                remote
                    .instruments
                    .agent
                    .record(step.start.elapsed().as_secs_f64(), &attrs);
            }
            if failed {
                span.set_status(Status::error(kind));
                span.set_attribute(KeyValue::new("error.type", kind));
                super::logs::exception("gen_ai.invoke_agent.exception", span.span_context(), kind);
            }
            span.end();
        }
        span.span_context().span_id().to_string()
    }
}
