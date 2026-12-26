use anyhow::Result;
use serde_json::json;
use x_model::*;

fn deployment(provider: &str) -> Profile {
    serde_json::from_value(json!({
        "provider": provider,
        "endpoint":"https://example.test/api",
        "model":"m"
    }))
    .unwrap()
}

#[test]
fn durable_round_replays_only_with_original_target() -> Result<()> {
    let original = deployment("deepseek");
    let reply = original.bind(Protocol::Chat.parse(json!({
        "choices":[{"finish_reason":"tool_calls","message":{
            "role":"assistant","reasoning_content":"native-marker",
            "tool_calls":[{"id":"c","function":{"name":"echo","arguments":"{}"}}]
        }}]
    }))?)?;
    assert!(Exchange::new("x".into(), vec![], reply.clone()).is_err());
    let turn = Turn::new(reply, vec![json!("ok")])?;
    let saved = Exchange::tools("first".into(), vec![turn])?;
    assert!(!format!("{saved:?} {:?}", saved.turns()).contains("native-marker"));
    let request = Request {
        history: vec![serde_json::from_slice(&serde_json::to_vec(&saved)?)?],
        prompt: "next".into(),
        ..Default::default()
    };
    let messages = &original.compile(&request)?["messages"];
    assert_eq!(messages[0]["content"], "first");
    assert_eq!(messages[1]["reasoning_content"], "native-marker");
    assert_eq!(messages[2]["tool_call_id"], "c");
    assert_eq!(messages[3]["content"], "next");
    for patch in [
        json!({"model":"n"}),
        json!({"protocol":"responses"}),
        json!({"endpoint":"https://other.test/api"}),
    ] {
        let changed = original.patched(serde_json::from_value(patch)?)?;
        assert!(changed.compile(&request).is_err());
        assert!(changed.bind(saved.turns()[0].reply.clone()).is_err());
    }
    let mut tampered = serde_json::to_value(&saved)?;
    tampered["turns"][0]["results"] = json!([]);
    assert!(
        original
            .compile(&Request {
                history: vec![serde_json::from_value(tampered)?],
                ..Default::default()
            })
            .is_err()
    );
    Ok(())
}

#[test]
fn unbound_history_cannot_be_sent() -> Result<()> {
    let profile = deployment("google");
    let reply = Reply::text(Protocol::Gemini, "answer".into());
    let mut req = Request {
        history: vec![Exchange::new("q".into(), vec![], reply.clone())?],
        ..Default::default()
    };
    assert!(profile.compile(&req).is_err());
    req.history[0] = Exchange::new("q".into(), vec![], profile.bind(reply)?)?;
    assert_eq!(profile.compile(&req)?["contents"][1]["role"], "model");
    assert!(Exchange::tools("x".into(), vec![]).is_err());
    Ok(())
}

#[test]
fn continuation_sends_only_the_new_tail() -> Result<()> {
    let mut p = deployment("openai");
    let reply = p.bind(p.protocol.parse(json!({
        "id":"r","status":"completed","output":[{"type":"message",
        "content":[{"type":"output_text","text":"ok"}]}],
        "usage":{"input_tokens":12,"output_tokens":6,"input_tokens_details":{"cached_tokens":3},
                 "output_tokens_details":{"reasoning_tokens":2},"total_tokens":18}
    }))?)?;
    assert_eq!(
        reply.tokens(),
        Usage {
            input: Some(12),
            output: Some(6),
            cached_input: Some(3),
            reasoning: Some(2),
            total: Some(18)
        }
    );
    let req = Request {
        history: vec![Exchange::new("before".into(), vec![], reply)?],
        prompt: "next".into(),
        ..Default::default()
    };
    assert_eq!(p.compile(&req)?["input"].as_array().unwrap().len(), 3);
    p.continuation = true;
    let body = p.compile(&req)?;
    assert_eq!(body["previous_response_id"], "r");
    assert_eq!(body["input"], json!([{"role":"user","content":"next"}]));
    Ok(())
}

#[test]
fn schema_and_reasoning_are_compiled_per_protocol() -> Result<()> {
    let mut req = Request::default();
    req.options.effort = Some("high".into());
    req.options.output = Some(StructuredOutput {
        name: "decision".into(),
        schema: json!({"type":"object","properties":{},"additionalProperties":false}),
    });
    for (provider, wire, schema, effort, value) in [
        (
            "openai",
            Protocol::Chat,
            "/response_format/json_schema/schema",
            "/reasoning_effort",
            "high",
        ),
        (
            "openai",
            Protocol::Responses,
            "/text/format/schema",
            "/reasoning/effort",
            "high",
        ),
        (
            "anthropic",
            Protocol::Messages,
            "/output_config/format/schema",
            "/output_config/effort",
            "high",
        ),
        (
            "google",
            Protocol::Gemini,
            "/generationConfig/responseJsonSchema",
            "/generationConfig/thinkingConfig/thinkingLevel",
            "HIGH",
        ),
    ] {
        let base = deployment(provider);
        assert!(base.compile(&req).is_err());
        let p = base.patched(serde_json::from_value(json!({
            "protocol":wire,"compat":{"json_schema":true},"reasoning":["high"],"streaming":false
        }))?)?;
        let body = p.compile(&req)?;
        assert_eq!(
            body.pointer(schema),
            Some(&req.options.output.as_ref().unwrap().schema)
        );
        assert_eq!(body.pointer(effort), Some(&json!(value)));
        assert!(base.streaming && !p.streaming);
        assert_eq!(
            serde_json::from_value::<Profile>(serde_json::to_value(&p)?)?.compile(&req)?,
            body
        );
    }
    Ok(())
}

#[test]
fn unsupported_combinations_and_secrets_fail_before_transport() -> Result<()> {
    let profile = deployment("deepseek");
    let p = profile.patched(serde_json::from_value(
        json!({"reasoning":["high","none"],"compat":{"disable_reasoning_tools":true}}),
    )?)?;
    let mut r = Request::default();
    r.options.effort = Some("high".into());
    assert_eq!(p.compile(&r)?["thinking"]["type"], "enabled");
    r.tools.push(Tool {
        name: "echo".into(),
        description: "".into(),
        schema: json!({"type":"object"}),
    });
    assert!(p.compile(&r).is_err());
    r.options.effort = Some("none".into());
    assert_eq!(p.compile(&r)?["thinking"]["type"], "disabled");
    for endpoint in [
        "https://u:p@example.test",
        "https://example.test?key=secret",
        "http://example.test",
    ] {
        assert!(
            p.patched(ProfilePatch {
                endpoint: Some(endpoint.into()),
                ..Default::default()
            })
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn stream_rejects_early_done_and_data_after_stop() -> Result<()> {
    let mut decoder = Decoder::new(Protocol::Chat);
    assert!(decoder.push(b"data: [DONE]\n\n", &mut |_| {}).is_err());
    let mut decoder = Decoder::new(Protocol::Chat);
    let mut events = vec![];
    let frame = format!(
        "\u{feff}data: {}\r\r",
        json!({"choices":[{"delta":{"content":"中文","reasoning_content":"hidden"},"finish_reason":"stop"}]})
    );
    for byte in frame.as_bytes() {
        decoder.push(&[*byte], &mut |event| events.push(event))?;
    }
    assert_eq!(events, vec![Update::Text("中文".into())]);
    assert!(decoder.push(frame.as_bytes(), &mut |_| {}).is_err());
    Ok(())
}
