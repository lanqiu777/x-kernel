use crate::{Call, Protocol, Reply};
use anyhow::{Context, Result, ensure};
use serde_json::Value;

fn string(v: &Value) -> Result<String> {
    Ok(v.as_str()
        .filter(|s| !s.is_empty())
        .context("missing identifier")?
        .into())
}
fn arguments(v: &Value) -> Result<Value> {
    Ok(serde_json::from_str(
        v.as_str().context("missing arguments")?,
    )?)
}

impl Protocol {
    /// Validate a completed wire response. Custom transports must call [crate::Profile::bind] before durable replay.
    pub fn parse(self, v: Value) -> Result<Reply> {
        ensure!(v["error"].is_null(), "provider error");
        let mut calls = vec![];
        let mut text = String::new();
        let usage = if self == Self::Gemini {
            &v["usageMetadata"]
        } else {
            &v["usage"]
        };
        let native = match self {
            Self::Chat => {
                let choice = &v["choices"][0];
                ensure!(
                    matches!(
                        choice["finish_reason"].as_str(),
                        Some("stop" | "tool_calls")
                    ),
                    "incomplete chat"
                );
                let msg = &choice["message"];
                text.push_str(msg["content"].as_str().unwrap_or_default());
                for f in msg["tool_calls"].as_array().into_iter().flatten() {
                    calls.push(Call {
                        id: string(&f["id"])?,
                        name: string(&f["function"]["name"])?,
                        args: arguments(&f["function"]["arguments"])?,
                    });
                }
                vec![msg.clone()]
            }
            Self::Responses => {
                ensure!(v["status"] == "completed", "incomplete response");
                let items = v["output"].as_array().context("missing output")?;
                for item in items {
                    match item["type"].as_str() {
                        Some("message") => {
                            for block in item["content"].as_array().into_iter().flatten() {
                                if block["type"] == "output_text" {
                                    text.push_str(block["text"].as_str().unwrap_or_default());
                                }
                            }
                        }
                        Some("function_call") => calls.push(Call {
                            id: string(&item["call_id"])?,
                            name: string(&item["name"])?,
                            args: arguments(&item["arguments"])?,
                        }),
                        _ => (),
                    }
                }
                items.clone()
            }
            Self::Messages => {
                ensure!(
                    matches!(
                        v["stop_reason"].as_str(),
                        Some("end_turn" | "stop_sequence" | "tool_use")
                    ),
                    "incomplete messages"
                );
                for block in v["content"].as_array().context("missing blocks")? {
                    match block["type"].as_str() {
                        Some("text") => text.push_str(block["text"].as_str().unwrap_or_default()),
                        Some("tool_use") => calls.push(Call {
                            id: string(&block["id"])?,
                            name: string(&block["name"])?,
                            args: block["input"].clone(),
                        }),
                        _ => (),
                    }
                }
                vec![serde_json::json!({"role":"assistant","content":v["content"]})]
            }
            Self::Gemini => {
                let c = &v["candidates"][0];
                ensure!(c["finishReason"] == "STOP", "incomplete candidate");
                for part in c["content"]["parts"].as_array().context("missing parts")? {
                    if part["thought"] != true {
                        text.push_str(part["text"].as_str().unwrap_or_default());
                    }
                    if let Some(f) = part.get("functionCall") {
                        calls.push(Call {
                            id: f["id"].as_str().unwrap_or_default().into(),
                            name: string(&f["name"])?,
                            args: f["args"].clone(),
                        });
                    }
                }
                vec![c["content"].clone()]
            }
        };
        ensure!(
            !calls.is_empty() || !text.is_empty(),
            "empty or refused response"
        );
        let mut ids = std::collections::HashSet::new();
        for call in &calls {
            ensure!(call.args.is_object(), "tool arguments must be an object");
            ensure!(
                call.id.is_empty() || ids.insert(&call.id),
                "duplicate tool call id"
            );
        }
        Ok(Reply {
            protocol: self,
            origin: None,
            summary: None,
            text,
            calls,
            usage: usage.clone(),
            native,
            response_id: v["id"].as_str().map(str::to_owned),
        })
    }
}
