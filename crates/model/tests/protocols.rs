use anyhow::Result;
use serde_json::{Value, json};
use x_model::*;

fn profile(p: Protocol) -> Profile {
    Profile {
        model: "test".into(),
        endpoint: "https://localhost".into(),
        protocol: p,
        deepseek: false,
        tools: true,
        streaming: true,
        developer: true,
        web_search: false,
        continuation: false,
        reasoning: vec!["high".into()],
        compat: Default::default(),
    }
}
fn decode(p: Protocol, events: Vec<Value>) -> Result<Reply> {
    let mut d = Decoder::new(p);
    for event in events {
        let line = format!("data: {event}\r\n\r\n");
        for b in line.as_bytes() {
            d.push(&[*b], &mut |_| {})?;
        }
    }
    d.finish()
}
#[test]
fn chat_split_arguments_and_native_replay() -> Result<()> {
    let mut p = profile(Protocol::Chat);
    p.deepseek = true;
    let reply = decode(
        p.protocol,
        vec![
            json!({"choices":[{"delta":{"reasoning_content":"opaque","tool_calls":[{"index":0,"id":"c","function":{"name":"echo","arguments":"{"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"total_tokens":2}}),
        ],
    )?;
    assert_eq!(reply.calls[0].args, json!({}));
    assert_eq!(reply.usage["total_tokens"], 2);
    let req = Request {
        instructions: "a".into(),
        turns: vec![Turn::new(reply, vec![json!("ok")])?],
        ..Default::default()
    };
    let wire = p.compile(&req)?;
    assert_eq!(wire["messages"][0]["role"], "system");
    assert_eq!(wire["messages"][2]["reasoning_content"], "opaque");
    assert_eq!(wire["messages"][3]["tool_call_id"], "c");
    Ok(())
}
#[test]
fn stateless_and_server_continuation_are_exclusive() -> Result<()> {
    let mut p = profile(Protocol::Responses);
    let reply = decode(
        p.protocol,
        vec![
            json!({"type":"response.completed","response":{"status":"completed","id":"a","output":[{"type":"reasoning","id":"r"},{"type":"function_call","call_id":"i","name":"echo","arguments":"{}"}]}}),
        ],
    )?;
    let req = Request {
        turns: vec![Turn::new(reply, vec![json!(1)])?],
        ..Default::default()
    };
    assert_eq!(p.compile(&req)?["input"][1]["id"], "r");
    p.continuation = true;
    let v = p.compile(&req)?;
    assert_eq!(v["previous_response_id"], "a");
    assert_eq!(v["input"].as_array().unwrap().len(), 1);
    p.deepseek = true;
    assert!(p.compile(&req).is_err());
    Ok(())
}

#[test]
fn messages_preserve_signed_blocks() -> Result<()> {
    let p = profile(Protocol::Messages);
    let reply = decode(
        p.protocol,
        vec![
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"signature":"signed"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","name":"echo","id":"1","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"partial_json":"{\"n\":1}"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
            json!({"type":"message_stop"}),
        ],
    )?;
    assert_eq!(reply.calls[0].args["n"], 1);
    let req = Request {
        turns: vec![Turn::new(reply, vec![json!("ok")])?],
        ..Default::default()
    };
    let v = p.compile(&req)?;
    assert_eq!(v["messages"][1]["content"][0]["signature"], "signed");
    assert_eq!(v["messages"][2]["content"][0]["tool_use_id"], "1");
    Ok(())
}

#[test]
fn gemini_parts_with_unicode_and_signature() -> Result<()> {
    let p = profile(Protocol::Gemini);
    let reply = decode(
        p.protocol,
        vec![
            json!({"candidates":[{"content":{"parts":[{"text":"中文"},{"thoughtSignature":"token","functionCall":{"name":"echo","args":{}}}]},"finishReason":"STOP"}]}),
        ],
    )?;
    assert_eq!(reply.text, "中文");
    let req = Request {
        turns: vec![Turn::new(reply, vec![json!("ok")])?],
        ..Default::default()
    };
    let wire = p.compile(&req)?;
    assert_eq!(wire["contents"][1]["parts"][1]["thoughtSignature"], "token");
    assert_eq!(
        wire["contents"][2]["parts"][0]["functionResponse"]["name"],
        "echo"
    );
    Ok(())
}

#[test]
fn unsupported_settings_and_truncation_fail_closed() {
    let p = profile(Protocol::Chat);
    let mut r = Request::default();
    r.options.search = true;
    assert!(p.compile(&r).is_err());
    assert!(
        decode(
            p.protocol,
            vec![json!({"choices":[{"delta":{"content":"early"}}]})]
        )
        .is_err()
    );
    assert!(
        p.protocol
            .parse(json!({"choices":[{"finish_reason":"length","message":{"content":"short"}}]}))
            .is_err()
    );
}

#[test]
fn selection_preserves_required_capabilities() -> Result<()> {
    let mut models = Models::default();
    let mut a = profile(Protocol::Chat);
    a.streaming = false;
    models.insert("offline", Client::new(a, String::new())?)?;
    let mut b = profile(Protocol::Responses);
    b.web_search = true;
    models.insert("search", Client::new(b, String::new())?)?;
    let mut request = Request::default();
    request.options.stream = true;
    request.options.search = true;
    assert!(models.select(&["offline"], &request).is_err());
    let selected = models.select(&["offline", "search"], &request)?;
    assert_eq!(selected.profile().protocol, Protocol::Responses);
    Ok(())
}

#[test]
fn foreign_native_records_are_rejected() -> Result<()> {
    let reply=Protocol::Chat.parse(json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"text"}}]}))?;
    let request = Request {
        turns: vec![Turn::new(reply, vec![])?],
        ..Default::default()
    };
    assert!(profile(Protocol::Gemini).compile(&request).is_err());
    Ok(())
}

#[test]
fn unfinished_block_cannot_dispatch_a_tool() {
    assert!(decode(Protocol::Messages,vec![
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"1","name":"echo","input":{}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
        json!({"type":"message_stop"})
    ]).is_err());
}
