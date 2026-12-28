//! Explicit endpoint profiles. No global history or implicit cross-provider fallback.
#![forbid(unsafe_code)]
mod compile;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Chat,
    Responses,
    Messages,
    Gemini,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "ProfilePatch")]
pub struct Profile {
    pub endpoint: String,
    pub model: String,
    pub protocol: Protocol,
    #[serde(default)]
    pub deepseek: bool,
    #[serde(default)]
    pub tools: bool,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub developer: bool,
    #[serde(default)]
    pub web_search: bool,
    #[serde(default)]
    pub continuation: bool,
    #[serde(default)]
    pub reasoning: Vec<String>,
    #[serde(default)]
    pub compat: Compatibility,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub stream: bool,
    pub search: bool,
    /// Requested model effort. None leaves the deployment default intact,
    /// while the explicit string "none" asks to turn thinking off.
    pub effort: Option<String>,
    /// Opt into the provider's separate, displayable reasoning channel.
    /// Keep the false value absent so existing journal identities still match.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reasoning_summary: bool,
    pub max_tokens: Option<u32>,
    pub output: Option<StructuredOutput>,
    pub retries: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Reply {
    protocol: Protocol,
    #[serde(default)]
    origin: Option<(String, String)>,
    pub text: String,
    pub calls: Vec<Call>,
    pub usage: Value,
    pub response_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    /// Opaque replay records. Never expose these in user-facing stream events.
    native: Vec<Value>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Turn {
    pub reply: Reply,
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
    pub fn new(reply: Reply, results: Vec<Value>) -> Result<Self> {
        ensure!(
            reply.calls.len() == results.len(),
            "one result per tool call required"
        );
        Ok(Self { reply, results })
    }
}

#[derive(Clone, Default)]
pub struct Request {
    pub instructions: String,
    pub prompt: String,
    pub tools: Vec<Tool>,
    pub options: Options,
    pub history: Vec<Exchange>,
    pub turns: Vec<Turn>,
}

/// Provisional output. Complete is emitted after validating the full reply.
#[derive(PartialEq)]
pub enum Update {
    Text(String),
    /// Opt-in display text, separate from answer tokens and native replay data.
    ReasoningSummary(String),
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

#[async_trait]
pub trait Model: Send + Sync {
    /// Optional deployment identity for capability checks and diagnostics.
    /// Custom transports can leave it unspecified. Do not log endpoint URLs.
    fn deployment(&self) -> Option<&Profile> {
        None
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
