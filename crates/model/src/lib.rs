//! Explicit endpoint profiles. No global history or implicit cross-provider fallback.
#![forbid(unsafe_code)]
#![deny(missing_docs)]
mod chunks;
mod compile;
pub mod discovery;
mod history;
mod http;
pub use history::Exchange;
mod profile;
pub use profile::{
    Compatibility, CompatibilityPatch, Effort, Plan, ProfilePatch, Provider, StructuredOutput,
};
mod usage;
pub use usage::Usage;
mod parse;
mod reasoning;
mod registry;
pub use registry::Models;
mod stream;
use anyhow::{Result, ensure};
use async_trait::async_trait;
pub use http::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use stream::Decoder;
use x_kernel::{Context, Manifest, Plugin};

/// Wire encoder and matching response parser for a deployment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    /// Chat Completions with message history and tool call IDs.
    Chat,
    /// Responses API with typed input and output items.
    Responses,
    /// Messages with ordered content blocks.
    Messages,
    /// GenerateContent with candidates and parts.
    Gemini,
}

/// Deployment declaration used by both local negotiation and wire compilation.
/// Deserialize through [ProfilePatch] to apply provider defaults.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "ProfilePatch")]
pub struct Profile {
    /// Full request URL without credentials. Gemini may use model and method placeholders.
    pub endpoint: String,
    /// Deployment or model identifier used by this endpoint.
    pub model: String,
    /// Wire format expected by the endpoint.
    pub protocol: Protocol,
    /// Use DeepSeek replay and request conventions on an OpenAI-style wire.
    #[serde(default)]
    pub deepseek: bool,
    /// Whether local tool declarations are accepted.
    #[serde(default)]
    pub tools: bool,
    /// Whether this deployment can produce SSE responses.
    #[serde(default)]
    pub streaming: bool,
    /// Use developer messages on compatible Chat deployments.
    #[serde(default)]
    pub developer: bool,
    /// Declare support for provider-hosted search on Responses.
    #[serde(default)]
    pub web_search: bool,
    /// Allow server-side response storage and continuation on supported deployments.
    #[serde(default)]
    pub continuation: bool,
    /// Accepted reasoning effort names, including any deployment-specific names.
    #[serde(default)]
    pub reasoning: Vec<String>,
    /// Additional deployment constraints.
    #[serde(default)]
    pub compat: Compatibility,
}

/// Per-call intent. Unsupported combinations fail during [Profile::negotiate].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    /// Request SSE output.
    pub stream: bool,
    /// Enable provider-hosted search. Retries must be disabled.
    pub search: bool,
    /// Requested model effort. None leaves the deployment default intact,
    /// while the explicit string "none" asks to turn thinking off.
    pub effort: Option<String>,
    /// Opt into the provider's separate, displayable reasoning channel.
    /// Keep the false value absent so existing journal identities still match.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reasoning_summary: bool,
    /// Requested output token limit. The default is 4096.
    pub max_tokens: Option<u32>,
    /// Optional schema for structured output.
    pub output: Option<StructuredOutput>,
    /// Retries for explicit 429 or 503 responses, at most three.
    pub retries: u8,
}

/// Function declaration sent to the model. Actual execution requires host authorization.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tool {
    /// Function name visible to the model.
    pub name: String,
    /// Function purpose and usage guidance.
    pub description: String,
    /// JSON Schema describing the arguments object.
    pub schema: Value,
}
/// Model-proposed call. Validate the name and arguments before invoking any implementation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Call {
    /// Provider call ID, possibly empty for Gemini.
    pub id: String,
    /// Proposed tool name. Check against the per-request allowlist.
    pub name: String,
    /// Parsed argument object. Protocol parsing does not enforce the host schema.
    pub args: Value,
}

/// One completed generation. Its serialized representation contains sensitive native replay data.
#[derive(Clone, Serialize, Deserialize)]
pub struct Reply {
    protocol: Protocol,
    #[serde(default)]
    origin: Option<(String, String)>,
    /// Final answer content, excluding separate reasoning blocks.
    pub text: String,
    /// Ordered tool proposals, possibly empty for a final answer.
    pub calls: Vec<Call>,
    /// Provider usage object. Use [Reply::tokens] for normalized counters.
    pub usage: Value,
    /// Server response identifier when supplied.
    pub response_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    /// Opaque replay records. Never expose these in user-facing stream events.
    native: Vec<Value>,
}

/// One model tool round with a result in the same position as each call.
#[derive(Clone, Serialize, Deserialize)]
pub struct Turn {
    /// Generation that proposed the calls.
    pub reply: Reply,
    /// Ordered JSON results from the host.
    pub results: Vec<Value>,
}
impl Reply {
    /// Create a vendor-neutral text reply for custom drivers.
    pub fn text(protocol: Protocol, text: String) -> Self {
        Self {
            protocol,
            origin: None,
            text,
            calls: vec![],
            usage: Value::Null,
            response_id: None,
            summary: None,
            native: vec![],
        }
    }
}
impl Turn {
    /// Pair a generation with ordered tool results, rejecting mismatched counts.
    pub fn new(reply: Reply, results: Vec<Value>) -> Result<Self> {
        ensure!(
            reply.calls.len() == results.len(),
            "one result per tool call required"
        );
        Ok(Self { reply, results })
    }
}

/// Inputs for one generation. Completed exchanges and the current prompt are separate.
#[derive(Clone, Default)]
pub struct Request {
    /// Instructions translated into the selected wire format.
    pub instructions: String,
    /// Current user message.
    pub prompt: String,
    /// Authorized declarations visible for this request.
    pub tools: Vec<Tool>,
    /// Intent negotiated against the deployment before dispatch.
    pub options: Options,
    /// Previous complete exchanges in chronological order.
    pub history: Vec<Exchange>,
    /// Settled tool rounds for the current prompt.
    pub turns: Vec<Turn>,
}

/// Provisional output. Complete is emitted after validating the full reply.
#[derive(PartialEq)]
pub enum Update {
    /// Incremental answer text, or the whole text for a buffered response.
    Text(String),
    /// Opt-in display text, separate from answer tokens and native replay data.
    ReasoningSummary(String),
    /// The full response passed validation.
    Complete,
}

impl std::fmt::Debug for Update {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(s) => f.debug_tuple("Text").field(&s.len()).finish(),
            Self::ReasoningSummary(s) => f.debug_tuple("ReasoningSummary").field(&s.len()).finish(),
            Self::Complete => f.write_str("Complete"),
        }
    }
}

/// Transport boundary for a single generation. Implementations must never execute proposed tools.
#[async_trait]
pub trait Model: Send + Sync {
    /// Optional deployment identity for capability checks and diagnostics.
    /// Custom transports can leave it unspecified. Do not log endpoint URLs.
    fn deployment(&self) -> Option<&Profile> {
        None
    }

    /// Observe decoded output-bearing stream events without exposing their contents.
    /// Transports unable to identify chunk boundaries should not infer them from text callbacks.
    async fn generate_observed(
        &self,
        r: &Request,
        emit: &mut (dyn FnMut(Update) + Send),
        _chunk: &mut (dyn FnMut() + Send),
    ) -> Result<Reply> {
        self.generate(r, emit).await
    }

    /// Generate one complete reply. Stream callbacks receive previews only.
    async fn generate(&self, r: &Request, emit: &mut (dyn FnMut(Update) + Send)) -> Result<Reply>;
}

#[async_trait]
impl Plugin for Client {
    fn manifest(&self) -> Manifest {
        Manifest::new("model").provides::<Client>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.provide(self.clone())
    }
}
