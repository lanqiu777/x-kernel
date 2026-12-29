//! Explicit, bounded probes of one deployment through its ordinary transport.
//! A successful API response is weaker evidence than an observed tool call.
//! No model-generated text or arguments survive in a report.
use crate::{
    Client, Model, Options, Protocol, Reply, Request, StructuredOutput, Tool, Update, http::Refusal,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::{Duration, Instant, timeout_at};

/// An independently tested feature or an intentionally untested permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// A non-streamed answer.
    Text,
    /// SSE with answer text and a successful completion.
    Streaming,
    /// A single, validated synthetic function call.
    Tools,
    /// JSON conforming to the synthetic schema.
    JsonSchema,
    /// Chat accepts a developer-role message.
    Developer,
    /// The deployment accepts the selected reasoning effort.
    Effort,
    /// A public reasoning display channel is actually returned.
    Summary,
    /// Tool use with the selected reasoning effort.
    ReasoningTools,
    /// Never exercised because a search may incur additional costs.
    WebSearch,
    /// Never exercised because enabling storage changes privacy semantics.
    Continuation,
}

/// Evidence for a probe. A rejection applies only to the precise probe;
/// silence, timeouts and quota failures are not proof of incompatibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// Expected wire output was observed and validated.
    Observed,
    /// A request field was accepted but the server may have ignored it.
    Accepted,
    /// HTTP 400 or 422 on this particular request.
    Rejected,
    /// No reliable inference can be drawn.
    Unknown,
    /// Intentionally omitted, incompatible or stopped by an earlier error.
    Skipped,
}

/// One cell in the deployment compatibility matrix.
#[derive(Serialize)]
pub struct Check {
    /// Feature under test.
    pub feature: Feature,
    /// Strength of the evidence.
    pub evidence: Evidence,
    /// Stable machine-readable diagnostic. No vendor response or error text.
    pub reason: &'static str,
    /// Time awaiting the deployment, absent for skipped probes.
    pub latency_ms: Option<u64>,
}

/// Results in probe order, scoped to the client and selected options.
#[derive(Serialize)]
pub struct Report {
    /// Maximum requested output tokens per generation.
    pub max_tokens: u32,
    /// Number of generation attempts, excluding skipped features.
    pub requests: u8,
    /// One row per feature, including skipped rows.
    pub checks: Vec<Check>,
}

const FEATURES: [Feature; 10] = [
    Feature::Text,
    Feature::Streaming,
    Feature::Tools,
    Feature::JsonSchema,
    Feature::Developer,
    Feature::Effort,
    Feature::Summary,
    Feature::ReasoningTools,
    Feature::WebSearch,
    Feature::Continuation,
];

fn probe(
    feature: Feature,
    client: &Client,
    options: &Options,
    limit: u32,
) -> Result<(Client, Request), &'static str> {
    let mut p = client.profile().clone();
    let mut req = Request {
        prompt: "Reply with OK.".into(),
        options: Options {
            max_tokens: Some(limit),
            ..Default::default()
        },
        ..Default::default()
    };
    p.continuation = false;
    p.web_search = false;
    if matches!(
        feature,
        Feature::Effort | Feature::Summary | Feature::ReasoningTools
    ) {
        req.options.effort = options.effort.clone();
        if options.effort.is_none() {
            return Err("select_effort");
        }
        if feature != Feature::Effort && options.effort.as_deref() == Some("none") {
            return Err("disabled");
        }
    }
    let schema = json!({
        "type":"object","properties":{"answer":{"type":"string","enum":["ok"]}},
        "required":["answer"],"additionalProperties":false
    });
    match feature {
        Feature::Text => {}
        Feature::Streaming => {
            p.streaming = true;
            req.options.stream = true;
        }
        Feature::Tools | Feature::ReasoningTools => {
            if feature == Feature::ReasoningTools && p.compat.disable_reasoning_tools {
                return Err("disabled");
            }
            p.tools = true;
            req.prompt =
                "Call studio_probe once with answer set to ok. Do not reply with text.".into();
            req.tools.push(Tool {
                name: "studio_probe".into(),
                description: "Echo a test value.".into(),
                schema,
            });
        }
        Feature::JsonSchema => {
            if p.deepseek {
                return Err("wire");
            }
            p.compat.json_schema = true;
            req.prompt = "Output only the JSON object requested by the response schema.".into();
            req.options.output = Some(StructuredOutput {
                name: "probe".into(),
                schema,
            });
        }
        Feature::Developer => {
            if p.protocol != Protocol::Chat || p.deepseek {
                return Err("wire");
            }
            p.developer = true;
            req.instructions = "Keep replies short.".into();
        }
        Feature::Effort => {}
        Feature::Summary => {
            if p.protocol == Protocol::Chat && !p.deepseek {
                return Err("wire");
            }
            req.options.reasoning_summary = true;
            req.prompt = "What is 17 times 19? Return only the answer.".into();
        }
        Feature::WebSearch | Feature::Continuation => return Err("privacy"),
    }
    p.negotiate(&req).map_err(|_| "configuration")?;
    Ok((client.with_profile(p), req))
}

fn evidence(feature: Feature, reply: &Reply, streamed: bool) -> (Evidence, &'static str) {
    use Evidence::*;
    let text = reply.calls.is_empty() && !reply.text.trim().is_empty();
    match feature {
        Feature::Tools | Feature::ReasoningTools => match reply.calls.as_slice() {
            [call] if call.name == "studio_probe" && call.args == json!({"answer":"ok"}) => {
                (Observed, "call")
            }
            _ => (Unknown, "no_valid_call"),
        },
        Feature::JsonSchema
            if text
                && serde_json::from_str::<Value>(&reply.text).ok()
                    == Some(json!({"answer":"ok"})) =>
        {
            (Observed, "schema_match")
        }
        Feature::Streaming if text && streamed => (Observed, "sse"),
        Feature::Summary
            if reply
                .reasoning_summary()
                .is_some_and(|s| !s.trim().is_empty()) =>
        {
            (Observed, "public_summary")
        }
        Feature::Developer | Feature::Effort if text => (Accepted, "field"),
        Feature::Text if text => (Observed, "answer"),
        _ => (Unknown, "no_evidence"),
    }
}

/// Only failures tied to a specific request format should permit probing
/// subsequent features. Never hammer a throttled or unreachable endpoint.
fn failure(error: &anyhow::Error) -> (Evidence, &'static str, bool) {
    match error.downcast_ref::<Refusal>().map(|e| e.0.as_u16()) {
        Some(400 | 422) => (Evidence::Rejected, "request", false),
        Some(401 | 403) => (Evidence::Unknown, "authentication", true),
        Some(402) => (Evidence::Unknown, "quota", true),
        Some(429) => (Evidence::Unknown, "rate_limit", true),
        Some(_) => (Evidence::Unknown, "endpoint", true),
        None if error.is::<reqwest::Error>() => (Evidence::Unknown, "transport", true),
        None => (Evidence::Unknown, "invalid_response", false),
    }
}

impl Client {
    /// Probe the configured endpoint, without changing this client or invoking
    /// tools. Obtain user consent before calling: up to eight sequential model
    /// requests may be billed. No retries, hosted search, conversation history,
    /// application prompts or server-side continuation are requested.
    ///
    /// Only the selected effort and output limit are taken from the options.
    /// Each request is bounded to 15 seconds, the entire run to 60 seconds.
    /// Dropping the future prevents further probes. A remote server may still
    /// finish a request it received before cancellation.
    pub async fn discover(&self, options: &Options) -> Report {
        let max_tokens = options
            .max_tokens
            .unwrap_or(256)
            .min(256)
            .min(self.profile().compat.output_limit.unwrap_or(256));
        let mut report = Report {
            max_tokens,
            requests: 0,
            checks: Vec::with_capacity(FEATURES.len()),
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut stopped = false;
        for feature in FEATURES {
            let mut check = Check {
                feature,
                evidence: Evidence::Skipped,
                reason: "stopped",
                latency_ms: None,
            };
            if !stopped && Instant::now() < deadline {
                match probe(feature, self, options, max_tokens) {
                    Err(reason) => check.reason = reason,
                    Ok((client, req)) => {
                        let start = Instant::now();
                        let mut streamed = false;
                        let limit = deadline.min(start + Duration::from_secs(15));
                        report.requests += 1;
                        let result = timeout_at(
                            limit,
                            client.generate(&req, &mut |u| {
                                if matches!(u,Update::Text(ref s) if !s.is_empty()) {
                                    streamed = true;
                                }
                            }),
                        )
                        .await;
                        check.latency_ms = Some(start.elapsed().as_millis() as u64);
                        (check.evidence, check.reason) = match result {
                            Ok(Ok(reply)) => evidence(feature, &reply, streamed),
                            Ok(Err(e)) => {
                                let (state, reason, halt) = failure(&e);
                                stopped = halt;
                                (state, reason)
                            }
                            Err(_) => {
                                stopped = true;
                                (Evidence::Unknown, "timeout")
                            }
                        };
                        if feature == Feature::Text && check.evidence != Evidence::Observed {
                            stopped = true
                        }
                    }
                }
            }
            report.checks.push(check);
        }
        report
    }
}
