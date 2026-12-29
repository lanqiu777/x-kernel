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

type Active = HashMap<(u64, u64), Context>;
#[derive(Clone, Default)]
pub(super) struct Steps(Arc<Mutex<Active>>);

impl Run {
    pub(super) fn parent(&self, agent: u64, turn: u64) -> Context {
        self.1
            .0
            .lock()
            .unwrap()
            .get(&(agent, turn))
            .unwrap_or(&self.0)
            .clone()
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
            .span_builder("agent.step")
            .with_attributes([
                KeyValue::new("gen_ai.agent.id", agent.to_string()),
                KeyValue::new("x_kernel.turn", turn as i64),
            ])
            .with_links(links)
            .start_with_context(tracer(), &self.0);
        let ctx = Context::new().with_span(span);
        let id = ctx.span().span_context().span_id().to_string();
        self.1.0.lock().unwrap().insert((agent, turn), ctx);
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
            self.1.0.lock().unwrap().remove(&(agent, turn))
        } else {
            self.1.0.lock().unwrap().get(&(agent, turn)).cloned()
        };
        let span = context.as_ref().unwrap_or(&self.0).span();
        let label = KeyValue::new("x_kernel.decision", kind);
        span.add_event(
            "scheduler.decision",
            vec![
                label.clone(),
                KeyValue::new("gen_ai.agent.id", agent.to_string()),
                KeyValue::new("x_kernel.inbox", inbox as i64),
            ],
        );
        if let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) {
            remote.decisions.add(1, &[label]);
            remote.inbox.record(inbox as u64, &[]);
        }
        if settle && context.is_some() {
            if failed {
                span.set_status(Status::error(kind));
            }
            span.end();
        }
        span.span_context().span_id().to_string()
    }
}
