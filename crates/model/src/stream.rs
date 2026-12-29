//! Decode SSE independently of HTTP packet and UTF-8 boundaries.
use crate::{Options, Profile, Protocol, Reply, Update, reasoning::Display};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Incremental decoder for a single SSE generation. Create a fresh decoder for each response.
pub struct Decoder {
    protocol: Protocol,
    display: Display,
    buffer: Vec<u8>,
    lines: Vec<String>,
    body: Value,
    parts: BTreeMap<u64, Value>,
    args: BTreeMap<u64, String>,
    open_blocks: BTreeSet<u64>,
    done: bool,
    ended: bool,
    skip_lf: bool,
    size: usize,
}

fn append(v: &mut Value, s: &Value) {
    if let Some(next) = s.as_str() {
        if let Value::String(buf) = v {
            buf.push_str(next);
        } else {
            *v = Value::String(next.into());
        }
    }
}

impl Decoder {
    /// A decoder without a deployment never surfaces reasoning as output.
    pub fn new(protocol: Protocol) -> Self {
        let body = match protocol {
            Protocol::Chat => json!({"choices":[{"message":{"role":"assistant"}}]}),
            Protocol::Gemini => json!({"candidates":[{"content":{"role":"model","parts":[]}}]}),
            _ => json!({}),
        };
        Self {
            protocol,
            display: Display::default(),
            body,
            buffer: vec![],
            lines: vec![],
            parts: BTreeMap::new(),
            args: BTreeMap::new(),
            open_blocks: BTreeSet::new(),
            done: false,
            ended: false,
            skip_lf: false,
            size: 0,
        }
    }

    /// Select the display policy negotiated for this particular request.
    pub fn for_request(profile: &Profile, options: &Options) -> Result<Self> {
        profile.validate_summary(options)?;
        Ok(Self {
            display: Display::new(profile, options),
            ..Self::new(profile.protocol)
        })
    }

    /// Consume arbitrary byte chunks and emit provisional deltas as frames complete.
    pub fn push(&mut self, bytes: &[u8], emit: &mut dyn FnMut(Update)) -> Result<()> {
        self.push_observed(bytes, emit, &mut || {})
    }
    pub(crate) fn push_observed(
        &mut self,
        bytes: &[u8],
        emit: &mut dyn FnMut(Update),
        chunk: &mut dyn FnMut(),
    ) -> Result<()> {
        for b in bytes {
            self.size += 1;
            ensure!(
                self.size <= 16 * 1024 * 1024 + 4,
                "model response too large"
            );
            if std::mem::take(&mut self.skip_lf) && *b == b'\n' {
                continue;
            }
            self.skip_lf = *b == b'\r';
            if !self.skip_lf && *b != b'\n' {
                self.buffer.push(*b);
                continue;
            }
            let data = std::mem::take(&mut self.buffer);
            let line = std::str::from_utf8(&data)?.trim_start_matches('\u{feff}');
            if line.is_empty() && !self.lines.is_empty() {
                let raw = std::mem::take(&mut self.lines).join("\n");
                ensure!(!self.ended, "data after stream terminator");
                if raw == "[DONE]" {
                    ensure!(self.done, "premature stream terminator");
                    self.ended = true;
                    continue;
                }
                let v: Value = serde_json::from_str(&raw)?;
                if crate::chunks::output(self.protocol, &v) {
                    chunk();
                }
                self.consume(v, emit)?;
            } else if let Some(s) = line.strip_prefix("data:") {
                self.lines.push(s.trim_start().to_owned());
            }
        }
        Ok(())
    }
    fn consume(&mut self, v: Value, emit: &mut dyn FnMut(Update)) -> Result<()> {
        ensure!(v["error"].is_null(), "provider stream error");
        if self.done {
            ensure!(
                self.protocol == Protocol::Chat
                    && v["choices"] == json!([])
                    && v["usage"].is_object(),
                "data after terminal event"
            );
            self.body["usage"] = v["usage"].clone();
            return Ok(());
        }
        let text = |s: &Value, emit: &mut dyn FnMut(Update)| {
            if let Some(s) = s.as_str() {
                emit(Update::Text(s.into()));
            }
        };
        match self.protocol {
            Protocol::Responses => match v["type"].as_str() {
                Some("response.output_text.delta") => text(&v["delta"], emit),
                Some("response.completed") => {
                    self.body = v["response"].clone();
                    self.done = true;
                }
                Some("response.failed" | "response.incomplete" | "error") => {
                    anyhow::bail!("response interrupted")
                }
                _ => self.display.response_delta(&v, emit),
            },
            Protocol::Chat => {
                let c = &v["choices"][0];
                let d = &c["delta"];
                self.display.append(&d["reasoning_content"], emit);
                text(&d["content"], emit);
                let msg = &mut self.body["choices"][0]["message"];
                for k in ["content", "reasoning_content"] {
                    if d[k].is_string() {
                        append(&mut msg[k], &d[k]);
                    }
                }
                for call in d["tool_calls"].as_array().into_iter().flatten() {
                    let slot = self
                        .parts
                        .entry(call["index"].as_u64().context("missing call index")?)
                        .or_insert_with(|| json!({"type":"function","function":{}}));
                    append(&mut slot["id"], &call["id"]);
                    for k in ["name", "arguments"] {
                        append(&mut slot["function"][k], &call["function"][k]);
                    }
                }
                if !c["finish_reason"].is_null() {
                    self.body["choices"][0]["finish_reason"] = c["finish_reason"].clone();
                    self.done = true;
                }
                if !v["usage"].is_null() {
                    self.body["usage"] = v["usage"].clone();
                }
            }
            Protocol::Messages => {
                let idx = v["index"].as_u64().unwrap_or_default();
                match v["type"].as_str() {
                    Some("message_start") => {
                        ensure!(v["message"].is_object(), "invalid message start");
                        self.body = v["message"].clone();
                    }
                    Some("content_block_start") => {
                        ensure!(
                            v["content_block"].is_object() && !self.parts.contains_key(&idx),
                            "invalid content block"
                        );
                        if v["content_block"]["type"] == "thinking" {
                            self.display.append(&v["content_block"]["thinking"], emit);
                        }
                        self.parts.insert(idx, v["content_block"].clone());
                        self.open_blocks.insert(idx);
                    }
                    Some("content_block_delta") => {
                        let d = &v["delta"];
                        ensure!(self.open_blocks.contains(&idx), "block is closed");
                        let block = self.parts.get_mut(&idx).context("unopened block")?;
                        if block["type"] == "text" {
                            text(&d["text"], emit);
                        } else if block["type"] == "thinking" && d["type"] == "thinking_delta" {
                            self.display.append(&d["thinking"], emit);
                        }
                        for key in ["text", "thinking", "signature"] {
                            if d.get(key).is_some() {
                                append(&mut block[key], &d[key]);
                            }
                        }
                        if let Some(fragment) = d["partial_json"].as_str() {
                            self.args.entry(idx).or_default().push_str(fragment);
                        }
                    }
                    Some("content_block_stop") => {
                        ensure!(self.open_blocks.remove(&idx), "unexpected block stop");
                        if let Some(raw) = self.args.remove(&idx) {
                            self.parts.get_mut(&idx).context("unknown block")?["input"] =
                                serde_json::from_str(&raw)?;
                        }
                    }
                    Some("message_delta") => {
                        self.body["stop_reason"] = v["delta"]["stop_reason"].clone();
                        if let Some(usage) = v["usage"].as_object() {
                            ensure!(
                                self.body["usage"].is_object() || self.body["usage"].is_null(),
                                "invalid token usage"
                            );
                            for (k, n) in usage {
                                self.body["usage"][k] = n.clone();
                            }
                        }
                    }
                    Some("message_stop") => self.done = true,
                    _ => (),
                }
            }
            Protocol::Gemini => {
                let c = &v["candidates"][0];
                for part in c["content"]["parts"].as_array().into_iter().flatten() {
                    if part["thought"] == true {
                        self.display.append(&part["text"], emit);
                    } else {
                        text(&part["text"], emit);
                    }
                    self.body["candidates"][0]["content"]["parts"]
                        .as_array_mut()
                        .unwrap()
                        .push(part.clone());
                }
                if !c["finishReason"].is_null() {
                    self.body["candidates"][0]["finishReason"] = c["finishReason"].clone();
                    self.done = true;
                }
                if !v["usageMetadata"].is_null() {
                    self.body["usageMetadata"] = v["usageMetadata"].clone();
                }
            }
        }
        Ok(())
    }

    /// Validate termination and return the completed response without a final preview callback.
    pub fn finish(self) -> Result<Reply> {
        self.finish_with(&mut |_| {})
    }

    /// Finish the current SSE frame, including a final summary-only event.
    pub fn finish_with(mut self, emit: &mut dyn FnMut(Update)) -> Result<Reply> {
        self.push(b"\n\n", emit)?;
        ensure!(
            self.done && self.args.is_empty() && self.open_blocks.is_empty(),
            "truncated stream"
        );
        let parts = Value::Array(self.parts.into_values().collect());
        match self.protocol {
            Protocol::Chat if parts != json!([]) => {
                self.body["choices"][0]["message"]["tool_calls"] = parts
            }
            Protocol::Messages => self.body["content"] = parts,
            _ => (),
        }
        let mut reply = self.protocol.parse(self.body)?;
        self.display.finish(&mut reply, emit);
        Ok(reply)
    }
}
