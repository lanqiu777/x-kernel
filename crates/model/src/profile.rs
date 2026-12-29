//! A provider preset defines defaults. Patches constrain one deployment.
use crate::{Profile, Protocol, Request};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Vendor preset. The wire protocol is selected separately.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Explicitly configured compatible endpoint with no implicit capabilities.
    #[default]
    Compatible,
    /// OpenAI Chat or Responses.
    Openai,
    /// DeepSeek Chat or Responses with vendor-specific replay.
    Deepseek,
    /// Anthropic Messages.
    Anthropic,
    /// Google Gemini.
    Google,
}

/// Effective constraints layered on top of a wire protocol.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Compatibility {
    /// Preset governing protocol compatibility.
    pub provider: Provider,
    /// Whether a named structured output schema is available.
    pub json_schema: bool,
    /// Use max_tokens on Chat instead of max_completion_tokens.
    pub legacy_tokens: bool,
    /// Reject explicit reasoning combined with local tools or search.
    pub disable_reasoning_tools: bool,
    /// Maximum allowed output tokens per generation, if known.
    pub output_limit: Option<u32>,
}

/// Optional overrides for an existing compatibility preset.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompatibilityPatch {
    /// Select a preset on creation. Patches cannot change providers.
    pub provider: Option<Provider>,
    /// Override support for structured output.
    pub json_schema: Option<bool>,
    /// Override the Chat token-limit field.
    pub legacy_tokens: Option<bool>,
    /// Override the joint reasoning and tool-use restriction.
    pub disable_reasoning_tools: Option<bool>,
    /// Replace the deployment output ceiling.
    pub output_limit: Option<u32>,
}

/// Missing fields retain inherited values. Explicit false overrides true.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfilePatch {
    /// Replace the full endpoint URL.
    pub endpoint: Option<String>,
    /// Replace the model identifier.
    pub model: Option<String>,
    /// Select a wire compatible with the preset.
    pub protocol: Option<Protocol>,
    /// Select a preset on creation. Patches cannot change providers.
    pub provider: Option<Provider>,
    /// Override the DeepSeek protocol conventions.
    pub deepseek: Option<bool>,
    /// Override support for local tool declarations.
    pub tools: Option<bool>,
    /// Override SSE support.
    pub streaming: Option<bool>,
    /// Override Chat developer role support.
    pub developer: Option<bool>,
    /// Override hosted search support.
    pub web_search: Option<bool>,
    /// Override server-side continuation support.
    pub continuation: Option<bool>,
    /// Replace the entire effort allowlist.
    pub reasoning: Option<Vec<String>>,
    /// Override individual deployment constraints.
    pub compat: Option<CompatibilityPatch>,
}

impl TryFrom<ProfilePatch> for Profile {
    type Error = anyhow::Error;
    fn try_from(p: ProfilePatch) -> Result<Self> {
        let provider = p
            .provider
            .or_else(|| p.compat.as_ref().and_then(|v| v.provider))
            .unwrap_or(if p.deepseek == Some(true) {
                Provider::Deepseek
            } else {
                Provider::Compatible
            });
        let builtin = provider != Provider::Compatible
            && (p.provider.is_some() || p.compat.as_ref().is_some_and(|v| v.provider.is_some()));
        let protocol = match (p.protocol, provider) {
            (Some(wire), _) => wire,
            (_, Provider::Openai) => Protocol::Responses,
            (_, Provider::Deepseek) => Protocol::Chat,
            (_, Provider::Anthropic) => Protocol::Messages,
            (_, Provider::Google) => Protocol::Gemini,
            (_, Provider::Compatible) => {
                anyhow::bail!("compatible endpoint requires an explicit protocol")
            }
        };
        let preset = Self {
            endpoint: String::new(),
            model: String::new(),
            protocol,
            deepseek: provider == Provider::Deepseek,
            tools: builtin,
            streaming: builtin,
            developer: false,
            web_search: false,
            continuation: false,
            reasoning: vec![],
            compat: Compatibility {
                provider,
                ..Default::default()
            },
        };
        preset.patched(p)
    }
}

/// Reasoning request negotiated from the deployment effort allowlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effort {
    /// Explicitly request thinking off where supported.
    Disabled,
    /// Minimal effort.
    Minimal,
    /// Low effort.
    Low,
    /// Medium effort.
    Medium,
    /// High effort.
    High,
    /// Extra-high effort, encoded as xhigh.
    ExtraHigh,
    /// Maximum effort, encoded as max.
    Max,
    /// Deployment-defined effort preserved verbatim.
    Custom(String),
}
impl Effort {
    fn from_name(name: &str) -> Self {
        match name {
            "none" => Self::Disabled,
            "minimal" => Self::Minimal,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::ExtraHigh,
            "max" => Self::Max,
            other => Self::Custom(other.into()),
        }
    }
    /// Canonical effort spelling before translation to the target wire.
    pub fn name(&self) -> &str {
        match self {
            Self::Disabled => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::ExtraHigh => "xhigh",
            Self::Max => "max",
            Self::Custom(v) => v,
        }
    }

    pub(crate) fn apply(&self, p: &Profile, body: &mut Value) {
        let e = self.name();
        match p.protocol {
            Protocol::Chat if p.deepseek && *self == Self::Disabled => {
                body["thinking"] = json!({"type":"disabled"})
            }
            Protocol::Chat => {
                if p.deepseek {
                    body["thinking"] = json!({"type":"enabled"});
                }
                body["reasoning_effort"] = json!(e);
            }
            Protocol::Responses => body["reasoning"] = json!({"effort":e}),
            Protocol::Messages if *self == Self::Disabled => {
                body["thinking"] = json!({"type":"disabled"})
            }
            Protocol::Messages => {
                body["thinking"] = json!({"type":"adaptive"});
                body["output_config"]["effort"] = json!(e);
            }
            Protocol::Gemini if *self == Self::Disabled => {
                body["generationConfig"]["thinkingConfig"] = json!({"thinkingBudget":0})
            }
            Protocol::Gemini => {
                body["generationConfig"]["thinkingConfig"] =
                    json!({"thinkingLevel":e.to_ascii_uppercase()})
            }
        }
    }
}

/// Named schema for generation. The transport checks the result is an object,
/// not full schema conformance. Validate business constraints at the consumer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredOutput {
    /// Short ASCII schema identifier.
    pub name: String,
    /// JSON Schema with an object root.
    pub schema: Value,
}
impl StructuredOutput {
    pub(crate) fn apply(&self, wire: Protocol, body: &mut Value) {
        match wire {
            Protocol::Chat => {
                body["response_format"] = json!({
                    "type":"json_schema","json_schema":{"name":self.name,"strict":true,"schema":self.schema}
                })
            }
            Protocol::Responses => {
                body["text"]["format"] = json!({
                    "type":"json_schema","name":self.name,"strict":true,"schema":self.schema
                })
            }
            Protocol::Messages => {
                body["output_config"]["format"] = json!({"type":"json_schema","schema":self.schema})
            }
            Protocol::Gemini => {
                body["generationConfig"]["responseMimeType"] = json!("application/json");
                body["generationConfig"]["responseJsonSchema"] = self.schema.clone();
            }
        }
    }
}

/// Resolved request choices after capability and history validation.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Validated effort. Absence keeps the provider default.
    pub effort: Option<Effort>,
    /// Resolved generation limit.
    pub max_tokens: u32,
    /// Whether the developer role was negotiated.
    pub developer: bool,
    /// Whether Chat should use max_tokens.
    pub legacy_tokens: bool,
}

impl Profile {
    /// Apply a deployment patch without mutating the source profile.
    pub fn patched(&self, patch: ProfilePatch) -> Result<Self> {
        let mut out = self.clone();
        if let Some(compat) = patch.compat {
            ensure!(
                compat.provider.is_none_or(|p| p == self.compat.provider),
                "conflicting provider presets"
            );
            let inherited = &mut out.compat;
            inherited.json_schema = compat.json_schema.unwrap_or(inherited.json_schema);
            inherited.legacy_tokens = compat.legacy_tokens.unwrap_or(inherited.legacy_tokens);
            inherited.disable_reasoning_tools = compat
                .disable_reasoning_tools
                .unwrap_or(inherited.disable_reasoning_tools);
            inherited.output_limit = compat.output_limit.or(inherited.output_limit);
        }
        ensure!(
            patch.provider.is_none_or(|p| p == out.compat.provider),
            "cannot switch provider in a patch"
        );
        macro_rules! replace_fields{
            ($($key:ident),+) => {$(if let Some(value)=patch.$key{out.$key=value;})+}
        }
        replace_fields!(
            endpoint,
            model,
            protocol,
            deepseek,
            tools,
            streaming,
            developer,
            web_search,
            continuation,
            reasoning
        );
        out.validate()?;
        Ok(out)
    }

    pub(crate) fn validate_endpoint(&self) -> Result<()> {
        let parsed = reqwest::Url::parse(&self.endpoint).context("invalid endpoint")?;
        // Persist endpoint identity without credentials. Use dedicated auth headers.
        ensure!(
            parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.fragment().is_none()
                && parsed.query_pairs().all(|(k, _)| k == "api-version"),
            "endpoint must not contain credentials or arbitrary query parameters"
        );
        ensure!(
            parsed.scheme() == "https"
                || (parsed.scheme() == "http"
                    && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
            "https required outside loopback"
        );
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        self.validate_endpoint()?;
        ensure!(!self.model.trim().is_empty(), "missing model");
        if self.endpoint.contains("{model}") {
            ensure!(
                self.model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                "invalid model template value"
            );
        }
        let openai_wire = matches!(self.protocol, Protocol::Chat | Protocol::Responses);
        let valid = match self.compat.provider {
            Provider::Compatible => !self.deepseek || openai_wire,
            Provider::Openai => openai_wire && !self.deepseek,
            Provider::Deepseek => openai_wire && self.deepseek,
            Provider::Anthropic => self.protocol == Protocol::Messages && !self.deepseek,
            Provider::Google => self.protocol == Protocol::Gemini && !self.deepseek,
        };
        ensure!(valid, "incompatible provider and wire protocol");
        ensure!(
            !self.continuation || (self.protocol == Protocol::Responses && !self.deepseek),
            "server state unavailable"
        );
        Ok(())
    }

    /// Validate request intent and history locally without sending a network request.
    pub fn negotiate(&self, r: &Request) -> Result<Plan> {
        self.validate()?;
        self.validate_history(r)?;
        let o = &r.options;
        ensure!(o.retries <= 3, "at most three retries");
        ensure!(
            o.retries == 0 || !o.search,
            "hosted search cannot be retried"
        );
        ensure!(!o.stream || self.streaming, "streaming disabled");
        ensure!(r.tools.is_empty() || self.tools, "tools disabled");
        ensure!(
            !o.search || (self.web_search && self.protocol == Protocol::Responses),
            "unsupported built-in search"
        );
        if let Some(output) = &o.output {
            ensure!(
                self.compat.json_schema && !self.deepseek,
                "structured output unavailable"
            );
            ensure!(
                !output.name.is_empty()
                    && output.name.len() <= 64
                    && output
                        .name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
                "invalid schema name"
            );
            ensure!(
                output.schema["type"] == "object",
                "output schema root must be object"
            );
        }
        let max_tokens = o.max_tokens.unwrap_or(4096);
        ensure!(
            max_tokens > 0
                && self
                    .compat
                    .output_limit
                    .is_none_or(|limit| max_tokens <= limit),
            "output token budget outside profile range"
        );
        let effort = if let Some(e) = &o.effort {
            ensure!(
                !e.is_empty() && self.reasoning.contains(e),
                "unsupported effort {e}"
            );
            ensure!(
                e == "none"
                    || !self.compat.disable_reasoning_tools
                    || (r.tools.is_empty() && !o.search),
                "reasoning and tools cannot be combined"
            );
            Some(Effort::from_name(e))
        } else {
            None
        };
        self.validate_summary(o)?;
        Ok(Plan {
            effort,
            max_tokens,
            developer: self.developer && !self.deepseek,
            legacy_tokens: self.deepseek || self.compat.legacy_tokens,
        })
    }
}
