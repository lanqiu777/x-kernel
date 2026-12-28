//! A projection of the provider's display channel. Never serialize arbitrary
//! response blocks to the UI. In particular, signatures, encrypted content
//! and redacted blocks must stay in the original replay envelope.
use crate::{Options, Profile, Protocol, Reply, Update};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

const LIMIT: usize = 16 * 1024;

impl Profile {
    pub(crate) fn validate_summary(&self, options: &Options) -> Result<()> {
        if !options.reasoning_summary {
            return Ok(());
        }
        ensure!(
            options.effort.as_deref() != Some("none"),
            "reasoning summary requires thinking"
        );
        ensure!(
            self.protocol != Protocol::Chat || self.deepseek,
            "reasoning summary unavailable on this chat deployment"
        );
        ensure!(
            self.protocol != Protocol::Messages || options.effort.is_some(),
            "messages summary requires adaptive thinking"
        );
        Ok(())
    }

    pub(crate) fn request_summary(&self, body: &mut Value) {
        match self.protocol {
            Protocol::Responses if !self.deepseek => body["reasoning"]["summary"] = json!("auto"),
            Protocol::Gemini => {
                body["generationConfig"]["thinkingConfig"]["includeThoughts"] = json!(true)
            }
            Protocol::Messages => body["thinking"]["display"] = json!("summarized"),
            // DeepSeek returns a dedicated reasoning channel when thinking is
            // enabled. It does not generate OpenAI-style summaries.
            Protocol::Chat | Protocol::Responses => {}
        }
    }
}

impl Reply {
    /// Optional provider-disclosed text, bounded independently of the native
    /// record. Providers can omit it even when requested. For DeepSeek this
    /// is its own reasoning output, not a separate summarization request.
    pub fn reasoning_summary(&self) -> Option<&str> {
        self.summary.as_deref()
    }
}

/// One per request. The byte budget spans all SSE deltas and tool blocks.
#[derive(Default)]
pub(crate) struct Display {
    enabled: bool,
    deepseek: bool,
    text: String,
    clipped: bool,
}

impl Display {
    pub(crate) fn new(profile: &Profile, options: &Options) -> Self {
        Self {
            enabled: options.reasoning_summary,
            deepseek: profile.deepseek,
            ..Self::default()
        }
    }

    /// Only accept the event for the selected provider. A Responses endpoint
    /// can emit different categories of reasoning events in the same stream.
    pub(crate) fn response_delta(&mut self, event: &Value, emit: &mut dyn FnMut(Update)) {
        let kind = if self.deepseek {
            "response.reasoning_text.delta"
        } else {
            "response.reasoning_summary_text.delta"
        };
        if event["type"] == kind {
            self.append(&event["delta"], emit);
        }
    }

    pub(crate) fn append(&mut self, fragment: &Value, emit: &mut dyn FnMut(Update)) {
        if !self.enabled || self.clipped {
            return;
        }
        if let Some(s) = fragment.as_str() {
            let end = s.floor_char_boundary(LIMIT - self.text.len());
            self.clipped = end < s.len();
            if end > 0 {
                self.text.push_str(&s[..end]);
                emit(Update::ReasoningSummary(s[..end].to_owned()));
            }
        }
    }

    /// Non-streaming providers and streams without summary deltas can deliver
    /// display text only in their final object. Avoid emitting it twice.
    pub(crate) fn finish(mut self, reply: &mut Reply, emit: &mut dyn FnMut(Update)) {
        if !self.enabled {
            return;
        }
        if self.text.is_empty() {
            for item in &reply.native {
                match reply.protocol {
                    Protocol::Chat if self.deepseek => {
                        self.append(&item["reasoning_content"], emit)
                    }
                    Protocol::Responses if item["type"] == "reasoning" => {
                        let (field, kind) = if self.deepseek {
                            ("content", "reasoning_text")
                        } else {
                            ("summary", "summary_text")
                        };
                        for part in item[field].as_array().into_iter().flatten() {
                            if part["type"] == kind {
                                self.append(&part["text"], emit);
                            }
                        }
                    }
                    Protocol::Messages => {
                        for block in item["content"].as_array().into_iter().flatten() {
                            if block["type"] == "thinking" {
                                self.append(&block["thinking"], emit);
                            }
                        }
                    }
                    Protocol::Gemini => {
                        for part in item["parts"].as_array().into_iter().flatten() {
                            if part["thought"] == true {
                                self.append(&part["text"], emit);
                            }
                        }
                    }
                    _ => (),
                }
            }
        }
        if !self.text.is_empty() {
            reply.summary = Some(self.text);
        }
    }
}
