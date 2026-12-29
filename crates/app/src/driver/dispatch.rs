//! Observe external calls inside the journal claim. Replaying a receipt
//! cannot spend tokens, emit deltas or increment request counters.
use super::{Journal, ModelDriver, Step, StreamEvent};
use crate::ModelSpan;
use anyhow::Result;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use x_model::{Model, Reply, Request, Update};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn identifier(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "custom".into())
}

fn category(error: &anyhow::Error) -> &'static str {
    let message = error.to_string();
    if message.contains("HTTP 401") || message.contains("HTTP 403") {
        "authentication"
    } else if message.contains("HTTP 429") {
        "rate_limit"
    } else if message.contains("HTTP 402") {
        "quota"
    } else if message.contains("HTTP ") {
        "http"
    } else if message.contains("request to model service") {
        "transport"
    } else {
        "model"
    }
}

impl ModelDriver {
    pub(super) async fn generate(
        &self,
        db: &Journal,
        step: Step,
        round: usize,
        model: &dyn Model,
        req: &Request,
        context: crate::ContextStats,
    ) -> Result<Reply> {
        let Step { agent, turn } = step;
        let profile = model.deployment();
        let provider = identifier(profile.map(|p| p.compat.provider));
        let protocol = identifier(profile.map(|p| p.protocol));
        let name = profile.map_or("custom", |p| p.model.as_str());
        let stream = req.options.stream;
        let quote = self.policy.quote(profile)?;
        let mut span = db.run().model(agent, turn, round, &provider, name, stream);
        let mut row = ModelSpan {
            trace_id: span.trace_id(),
            span_id: span.span_id(),
            agent,
            turn,
            round,
            model: name.into(),
            provider,
            protocol,
            stream,
            effort: req.options.effort.clone(),
            search: req.options.search,
            tools: req.tools.iter().map(|tool| tool.name.clone()).collect(),
            started_ms: now(),
            finished_ms: None,
            first_token_ms: None,
            status: "running".into(),
            error: None,
            usage: Default::default(),
            summary: None,
            context,
            cost_microusd: None,
            session_token_limit: self.policy.session_token_limit,
            session_cost_limit_microusd: self.policy.session_cost_limit_microusd,
        };
        // The private claim is already durable. Diagnostic storage failure
        // must not strand that claim before dispatch.
        if db.record_model(&row).await.is_err() {
            log::warn!(target: "x_kernel", "model.record_failed");
        }
        let start = Instant::now();
        let display = agent == 1 && req.options.reasoning_summary;
        let result = model
            .generate_observed(
                req,
                &mut |update| {
                    match &update {
                        Update::Text(s)
                            if !s.is_empty() && stream && row.first_token_ms.is_none() =>
                        {
                            row.first_token_ms = Some(start.elapsed().as_millis() as u64);
                        }
                        Update::ReasoningSummary(_) if !display => return,
                        _ => {}
                    }
                    self.stream.emit(&StreamEvent {
                        agent,
                        turn,
                        round,
                        update,
                    });
                },
                &mut || span.chunk(),
            )
            .await;
        row.finished_ms = Some(now());
        match &result {
            Ok(reply) => {
                row.status = "completed".into();
                row.usage = reply.tokens();
                row.cost_microusd = quote.cost(row.usage);
                if display {
                    row.summary = reply.reasoning_summary().map(String::from);
                }
            }
            Err(error) => {
                row.status = "failed".into();
                row.error = Some(category(error).into());
            }
        }
        let reply = result.as_ref().ok();
        span.metadata(
            req.options.max_tokens,
            req.options.effort.as_deref().filter(|e| *e != "none"),
            reply.and_then(|r| r.response_id.as_deref()),
        );
        span.breakdown(
            row.usage.cached_input,
            reply.and_then(|r| r.usage["cache_creation_input_tokens"].as_u64()),
            row.usage.reasoning,
            row.cost_microusd,
        );
        span.outcome(
            result.as_ref().err().map(category),
            row.usage.input,
            row.usage.output,
        );
        // Observability must never prevent settlement of a successful call.
        if db.record_model(&row).await.is_err() {
            log::warn!(target: "x_kernel", "model.record_failed");
        }
        result
    }
}
