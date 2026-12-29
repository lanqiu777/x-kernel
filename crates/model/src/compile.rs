use crate::{Profile, Protocol::*, Request, Turn};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

impl Profile {
    /// Negotiate locally and encode the request. The result may contain sensitive conversation data.
    pub fn compile(&self, r: &Request) -> Result<Value> {
        let opts = &r.options;
        let plan = self.negotiate(r)?;
        let limit = plan.max_tokens;
        let mut body = json!({"model":self.model,"stream":opts.stream});
        let mut history = vec![];
        match self.protocol {
            Chat => {
                body[if plan.legacy_tokens {
                    "max_tokens"
                } else {
                    "max_completion_tokens"
                }] = json!(limit);
                if !r.instructions.is_empty() {
                    let role = if plan.developer {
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
        if let Some(e) = &plan.effort {
            e.apply(self, &mut body);
        }
        if opts.reasoning_summary {
            self.request_summary(&mut body);
        }
        if let Some(output) = &opts.output {
            output.apply(self.protocol, &mut body);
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
        self.replay(r, &mut body, &mut history)?;
        body[match self.protocol {
            Responses => "input",
            Gemini => "contents",
            _ => "messages",
        }] = Value::Array(history);
        Ok(body)
    }

    pub(crate) fn results(&self, turn: &Turn, history: &mut Vec<Value>) -> Result<()> {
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
