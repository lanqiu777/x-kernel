//! Count output-bearing SSE events once, before presentation filtering.
//! This path observes presence only and never exports the contents.
use crate::Protocol;
use serde_json::Value;

fn present(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty())
}
fn call(v: &Value) -> bool {
    present(&v["name"])
        || present(&v["arguments"])
        || v["args"].as_object().is_some_and(|a| !a.is_empty())
}

pub(super) fn output(p: Protocol, v: &Value) -> bool {
    match p {
        Protocol::Chat => {
            let d = &v["choices"][0]["delta"];
            ["content", "refusal", "reasoning_content", "reasoning"]
                .iter()
                .any(|k| present(&d[k]))
                || d["tool_calls"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|f| call(&f["function"])))
        }
        Protocol::Responses => match v["type"].as_str() {
            Some(
                "response.output_text.delta"
                | "response.refusal.delta"
                | "response.reasoning_summary_text.delta"
                | "response.reasoning_text.delta"
                | "response.function_call_arguments.delta",
            ) => present(&v["delta"]),
            Some("response.output_item.added") => {
                v["item"]["type"] == "function_call" && call(&v["item"])
            }
            _ => false,
        },
        Protocol::Messages => match v["type"].as_str() {
            Some("content_block_delta") => ["text", "thinking", "partial_json"]
                .iter()
                .any(|k| present(&v["delta"][k])),
            Some("content_block_start") => ["text", "thinking", "name", "data"]
                .iter()
                .any(|k| present(&v["content_block"][k])),
            _ => false,
        },
        Protocol::Gemini => v["candidates"][0]["content"]["parts"]
            .as_array()
            .is_some_and(|parts| {
                parts.iter().any(|part| {
                    present(&part["text"])
                        || call(&part["functionCall"])
                        || present(&part["inlineData"]["data"])
                })
            }),
    }
}

#[test]
fn ignores_bookkeeping_and_keeps_hidden_output_timing() {
    use serde_json::json;
    assert!(!output(
        Protocol::Messages,
        &json!({"type":"content_block_delta","delta":{"signature":"private"}})
    ));
    assert!(!output(
        Protocol::Chat,
        &json!({"choices":[{"delta":{"role":"assistant","content":""}}]})
    ));
    assert!(output(
        Protocol::Chat,
        &json!({"choices":[{"delta":{"reasoning_content":"private"}}]})
    ));
    assert!(output(
        Protocol::Responses,
        &json!({"type":"response.function_call_arguments.delta","delta":"{"})
    ));
    assert!(output(
        Protocol::Gemini,
        &json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"test"}}]}}]})
    ));
}
