use crate::{Profile, Protocol::*, Request, Turn};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

impl Profile {
    pub fn compile(&self, r: &Request) -> Result<Value> {
        let opts = &r.options;
        ensure!(!self.model.is_empty(), "missing model");
        ensure!(
            !self.deepseek || matches!(self.protocol, Chat | Responses),
            "invalid DeepSeek protocol"
        );
        ensure!(!opts.stream || self.streaming, "streaming disabled");
        ensure!(r.tools.is_empty() || self.tools, "tools disabled");
        ensure!(
            !opts.search || (self.web_search && self.protocol == Responses),
            "unsupported built-in search"
        );
        ensure!(
            !self.continuation || (self.protocol == Responses && !self.deepseek),
            "server state unavailable"
        );
        for turn in &r.turns {
            ensure!(
                turn.reply.protocol == self.protocol,
                "cannot replay across protocols"
            );
            if let Some((endpoint, model)) = &turn.reply.origin {
                ensure!(
                    endpoint == &self.endpoint && model == &self.model,
                    "replay belongs to a different endpoint or model"
                );
            }
        }
        let limit = opts.max_tokens.unwrap_or(4096);
        ensure!(limit > 0, "empty token budget");
        let mut body = json!({"model":self.model,"stream":opts.stream});
        let mut history = vec![];
        match self.protocol {
            Chat => {
                body[if self.deepseek {
                    "max_tokens"
                } else {
                    "max_completion_tokens"
                }] = json!(limit);
                if !r.instructions.is_empty() {
                    let role = if self.developer && !self.deepseek {
                        "developer"
                    } else {
                        "system"
                    };
                    history.push(json!({"role":role,"content":r.instructions}));
                }
            }
            Responses => {
                body["instructions"] = json!(r.instructions);
                body["max_output_tokens"] = json!(limit);
                body["store"] = json!(self.continuation);
            }
            Messages => {
                body["max_tokens"] = json!(limit);
                if !r.instructions.is_empty() {
                    body["system"] = json!(r.instructions);
                }
            }
            Gemini => {
                body = json!({"generationConfig":{"maxOutputTokens":limit}});
                if !r.instructions.is_empty() {
                    body["systemInstruction"] = json!({"parts":[{"text":r.instructions}]});
                }
            }
        }
        if let Some(e) = &opts.effort {
            ensure!(self.reasoning.contains(e), "unsupported effort {e}");
            match self.protocol {
                Chat => {
                    if self.deepseek && e == "none" {
                        body["thinking"] = json!({"type":"disabled"});
                    } else {
                        if self.deepseek {
                            body["thinking"] = json!({"type":"enabled"});
                        }
                        body["reasoning_effort"] = json!(e);
                    }
                }
                Responses => body["reasoning"] = json!({"effort":e}),
                Messages => {
                    if e == "none" {
                        body["thinking"] = json!({"type":"disabled"});
                    } else {
                        body["thinking"] = json!({"type":"adaptive"});
                        body["output_config"] = json!({"effort":e});
                    }
                }
                Gemini => {
                    body["generationConfig"]["thinkingConfig"] =
                        json!({"thinkingLevel":e.to_ascii_uppercase()})
                }
            }
        }
        let mut tools = Vec::new();
        for t in &r.tools {
            let def = json!({"name":t.name,"description":t.description,"parameters":t.schema});
            let tool = match self.protocol {
                Chat => json!({"type":"function","function":def}),
                Responses => json!({
                    "type":"function","name":t.name,"description":t.description,
                    "parameters":t.schema,"strict":false
                }),
                Messages => {
                    json!({"name":t.name,"description":t.description,"input_schema":t.schema})
                }
                Gemini => def,
            };
            tools.push(tool);
        }
        if opts.search {
            tools.push(json!({"type":"web_search"}));
        }
        if !tools.is_empty() {
            body["tools"] = if self.protocol == Gemini {
                json!([{"functionDeclarations":tools}])
            } else {
                json!(tools)
            };
        }
        if self.continuation
            && let Some(last) = r.turns.last()
        {
            body["previous_response_id"] = json!(
                last.reply
                    .response_id
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("missing response id"))?
            );
            self.results(last, &mut history)?;
        } else {
            history.push(if self.protocol == Gemini {
                json!({"role":"user","parts":[{"text":r.prompt}]})
            } else {
                json!({"role":"user","content":r.prompt})
            });
            for turn in &r.turns {
                history.extend(turn.reply.native.iter().cloned());
                self.results(turn, &mut history)?;
            }
        }
        body[match self.protocol {
            Responses => "input",
            Gemini => "contents",
            _ => "messages",
        }] = Value::Array(history);
        Ok(body)
    }

    fn results(&self, turn: &Turn, history: &mut Vec<Value>) -> Result<()> {
        ensure!(
            turn.reply.calls.len() == turn.results.len(),
            "mismatched tool results"
        );
        let mut parts = vec![];
        for (call, result) in turn.reply.calls.iter().zip(&turn.results) {
            let output = result.to_string();
            match self.protocol {
                Chat => history.push(json!({
                    "role": "tool", "tool_call_id": call.id, "content": output
                })),
                Responses => history.push(json!({
                    "type": "function_call_output", "call_id": call.id, "output": output
                })),
                Messages => parts.push(json!({
                    "type": "tool_result", "tool_use_id": call.id, "content": output
                })),
                Gemini => {
                    let mut part = json!({
                        "functionResponse": {"name": call.name, "response": {"result": result}}
                    });
                    if !call.id.is_empty() {
                        part["functionResponse"]["id"] = json!(call.id);
                    }
                    parts.push(part);
                }
            }
        }
        if !parts.is_empty() {
            history.push(if self.protocol == Gemini {
                json!({"role":"user","parts":parts})
            } else {
                json!({"role":"user","content":parts})
            });
        }
        Ok(())
    }
}
