//! Reasoning presentation is opt-in and independent of opaque native replay.
use anyhow::Result;
use serde_json::{Value, json};
use x_model::{Decoder, Options, Profile, Protocol, Reply, Request, Update};

fn profile(provider: &str, protocol: &str) -> Profile {
    serde_json::from_value(json!({
        "provider": provider, "protocol": protocol, "model":"fixture",
        "endpoint":"https://example.test/api", "reasoning":["none","high"]
    }))
    .unwrap()
}

fn options(show: bool) -> Options {
    Options {
        effort: Some("high".into()),
        reasoning_summary: show,
        ..Options::default()
    }
}

fn decode(p: &Profile, show: bool, rows: &[Value]) -> Result<(Reply, Vec<Update>)> {
    let mut stream = Decoder::for_request(p, &options(show))?;
    let mut events = vec![];
    for row in rows {
        let s = format!("data: {row}\n\n");
        for bytes in s.as_bytes().chunks(3) {
            stream.push(bytes, &mut |e| events.push(e))?;
        }
    }
    let reply = stream.finish_with(&mut |e| events.push(e))?;
    Ok((reply, events))
}

#[test]
fn thinking_and_presentation_have_distinct_wire_controls() -> Result<()> {
    let mut request = Request {
        options: options(true),
        ..Request::default()
    };
    let claude = profile("anthropic", "messages");
    let gemini = profile("google", "gemini");
    let chat = profile("deepseek", "chat");
    let responses = profile("openai", "responses");
    assert_eq!(
        claude.compile(&request)?["thinking"],
        json!({"type":"adaptive","display":"summarized"})
    );
    assert_eq!(
        responses.compile(&request)?["reasoning"],
        json!({"effort":"high","summary":"auto"})
    );
    assert_eq!(
        gemini.compile(&request)?["generationConfig"]["thinkingConfig"],
        json!({"thinkingLevel":"HIGH","includeThoughts":true})
    );
    assert_eq!(chat.compile(&request)?["thinking"]["type"], "enabled");
    assert_eq!(
        profile("deepseek", "responses").compile(&request)?["reasoning"],
        json!({"effort":"high"})
    );
    assert!(profile("openai", "chat").compile(&request).is_err());
    request.options.effort = None;
    assert!(claude.compile(&request).is_err());
    assert_eq!(
        responses.compile(&request)?["reasoning"],
        json!({"summary":"auto"})
    );
    request.options.effort = Some("none".into());
    assert!(responses.compile(&request).is_err());
    request.options.reasoning_summary = false;
    assert_eq!(
        gemini.compile(&request)?["generationConfig"]["thinkingConfig"],
        json!({"thinkingBudget":0})
    );
    assert_eq!(
        chat.compile(&request)?["thinking"],
        json!({"type":"disabled"})
    );
    assert_eq!(
        responses.compile(&request)?["reasoning"],
        json!({"effort":"none"})
    );
    assert_eq!(
        claude.compile(&request)?["thinking"],
        json!({"type":"disabled"})
    );
    // Old journals use the serialized options in replay identities.
    assert!(
        serde_json::to_value(&request.options)?
            .get("reasoning_summary")
            .is_none()
    );
    Ok(())
}

#[test]
fn display_channels_are_provider_specific_and_never_mixed_with_text() -> Result<()> {
    let completed = json!({"type":"response.completed","response":{"status":"completed","output":[
        {"type":"reasoning","encrypted_content":"cipher","content":[{"type":"reasoning_text","text":"raw"}],
         "summary":[{"type":"summary_text","text":"摘要"}]},
        {"type":"message","content":[{"type":"output_text","text":"ok"}]}]}});
    let rows = vec![
        json!({"type":"response.reasoning_text.delta","delta":"raw"}),
        json!({"type":"response.reasoning_summary_text.delta","delta":"摘要"}),
        json!({"type":"response.output_text.delta","delta":"ok"}),
        completed.clone(),
    ];
    let openai = profile("openai", "responses");
    let (fallback, events) = decode(&openai, true, &[completed])?;
    assert_eq!(events, vec![Update::ReasoningSummary("摘要".into())]);
    assert_eq!(fallback.reasoning_summary(), Some("摘要"));
    let (deepseek, events) = decode(&profile("deepseek", "responses"), true, &rows)?;
    assert_eq!(
        events,
        vec![
            Update::ReasoningSummary("raw".into()),
            Update::Text("ok".into())
        ]
    );
    assert_eq!(deepseek.reasoning_summary(), Some("raw"));
    for (deployment, frames) in [
        (openai, rows),
        (
            profile("deepseek", "chat"),
            vec![
                json!({"choices":[{"delta":{"reasoning_content":"摘要"}}]}),
                json!({"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}),
            ],
        ),
        (
            profile("anthropic", "messages"),
            vec![
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"摘要"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"cipher"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
                json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ok"}}),
                json!({"type":"content_block_stop","index":1}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
                json!({"type":"message_stop"}),
            ],
        ),
        (
            profile("google", "gemini"),
            vec![
                json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"摘要","thoughtSignature":"cipher"}]}}]}),
                json!({"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}]}),
            ],
        ),
    ] {
        let (reply, events) = decode(&deployment, true, &frames)?;
        assert_eq!(reply.reasoning_summary(), Some("摘要"));
        assert_eq!(reply.text, "ok");
        assert_eq!(
            events,
            vec![
                Update::ReasoningSummary("摘要".into()),
                Update::Text("ok".into())
            ]
        );
        assert!(!format!("{events:?} {reply:?}").contains("摘要"));
        let restored: Reply = serde_json::from_value(serde_json::to_value(reply)?)?;
        assert_eq!(restored.reasoning_summary(), Some("摘要"));
        let (reply, events) = decode(&deployment, false, &frames)?;
        assert_eq!(reply.reasoning_summary(), None);
        assert_eq!(events, vec![Update::Text("ok".into())]);
        assert_eq!(reply.text, "ok");
    }
    Ok(())
}

#[test]
fn summary_budget_preserves_a_utf8_prefix_and_full_replay() -> Result<()> {
    let body = "测".repeat(8_000);
    let frames = vec![
        json!({"choices":[{"delta":{"reasoning_content":body}}]}),
        json!({"choices":[{"delta":{"reasoning_content":"tail","content":"ok"},"finish_reason":"stop"}]}),
    ];
    let (reply, events) = decode(&profile("deepseek", "chat"), true, &frames)?;
    let prefix = "测".repeat(16 * 1024 / 3);
    assert_eq!(reply.reasoning_summary(), Some(prefix.as_str()));
    assert_eq!(
        events,
        vec![Update::ReasoningSummary(prefix), Update::Text("ok".into())]
    );
    assert_eq!(
        serde_json::to_value(reply)?["native"][0]["reasoning_content"],
        body + "tail"
    );
    let reply = Protocol::Chat.parse(json!({"choices":[{"finish_reason":"stop","message":{"content":"ok","reasoning_content":"private"}}]}))?;
    assert_eq!(reply.reasoning_summary(), None);
    Ok(())
}

#[tokio::test]
async fn non_streaming_client_projects_only_requested_display_fields() -> Result<()> {
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };
    use x_model::{Client, Model};
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", socket.local_addr()?);
    let fixtures = [
        (
            "openai",
            "responses",
            json!({"status":"completed","output":[
                {"type":"reasoning","summary":[{"type":"summary_text","text":"display"}],
                 "content":[{"type":"reasoning_text","text":"ignored"}],"encrypted_content":"cipher"},
                {"type":"message","content":[{"type":"output_text","text":"answer"}]}
            ]}),
        ),
        (
            "deepseek",
            "chat",
            json!({"choices":[{"finish_reason":"stop","message":{
                "content":"answer","reasoning_content":"display"
            }}]}),
        ),
        (
            "google",
            "gemini",
            json!({"candidates":[{"finishReason":"STOP","content":{"parts":[
                {"thought":true,"text":"display","thoughtSignature":"cipher"},{"text":"answer"}
            ]}}]}),
        ),
        (
            "anthropic",
            "messages",
            json!({"stop_reason":"end_turn","content":[
                {"type":"thinking","thinking":"display","signature":"cipher"},
                {"type":"redacted_thinking","data":"cipher","thinking":"ignored"},
                {"type":"text","text":"answer"}
            ]}),
        ),
    ];
    for (provider, protocol, output) in fixtures {
        let mut deployment = profile(provider, protocol);
        deployment.endpoint = endpoint.clone();
        let client = Client::new(deployment, String::new())?;
        assert_eq!(client.deployment().unwrap().endpoint, endpoint);
        for show in [true, false] {
            let mut events = vec![];
            let request = Request {
                options: options(show),
                ..Default::default()
            };
            let mut emit = |event| events.push(event);
            let response = async {
                let (io, _) = socket.accept().await?;
                let mut reader = BufReader::new(io);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    anyhow::ensure!(reader.read_line(&mut line).await? > 0, "unexpected EOF");
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(bytes) = line.to_ascii_lowercase().strip_prefix("content-length: ")
                    {
                        length = bytes.trim().parse()?;
                    }
                }
                reader.read_exact(&mut vec![0; length]).await?;
                let body = output.to_string();
                reader.get_mut().write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()
                ).as_bytes()).await?;
                Ok::<_, anyhow::Error>(())
            };
            let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::try_join!(client.generate(&request, &mut emit), response)
            })
            .await??;
            assert_eq!(result.reasoning_summary(), show.then_some("display"));
            assert_eq!(result.text, "answer");
            let mut expected = vec![];
            if show {
                expected.push(Update::ReasoningSummary("display".into()));
            }
            expected.extend([Update::Text("answer".into()), Update::Complete]);
            assert_eq!(events, expected);
        }
    }
    Ok(())
}
