use super::*;
use crate::demo::Demo;
use axum::{http::HeaderMap, response::IntoResponse};
use std::fs;
use tokio::net::TcpListener;

fn setup() -> (Demo, Application, Providers) {
    let app = Application::new(
        serde_json::from_value(json!({
            "model":{"provider":"openai","endpoint":"https://example.org","model":"startup"},
            "instructions":"private startup instruction"
        }))
        .unwrap(),
    )
    .unwrap()
    .with_keys("startup-secret".into(), String::new());
    let dir = Demo(std::env::temp_dir().join(crate::random_hex::<16>().unwrap()));
    let providers = Providers::open(&dir.0, &app).unwrap();
    (dir, app, providers)
}

fn draft(key: &str) -> Draft {
    serde_json::from_value(json!({
        "name":"Local",
        "model":{"provider":"deepseek","endpoint":"https://example.com/chat","model":"my-model",
            "reasoning":["none","high"],"compat":{"disable_reasoning_tools":true}},
        "options":{"stream":true,"effort":"high"},
        "key":key,
    }))
    .unwrap()
}

#[test]
fn secrets_are_write_only_and_bound_to_one_endpoint() {
    let (dir, app, providers) = setup();
    let id = providers.save(draft("only-in-memory")).ok().unwrap();
    assert!(providers.save(draft("different-secret")).is_err());
    assert_eq!(providers.model("default").as_deref(), Some("startup"));
    assert_eq!(providers.model(&id).as_deref(), Some("my-model"));
    let app2 = providers.apply(&app, Some(&id)).ok().unwrap();
    assert_eq!(app2.config().model.endpoint, "https://example.com/chat");
    assert_eq!(app.config().model.endpoint, "https://example.org");
    let public = json!(providers.list());
    assert_eq!(public[0]["ready"], true);
    assert_eq!(public[0]["requires_key"], true);
    assert_eq!(public[0]["model"]["compat"]["provider"], "deepseek");
    let path = dir.0.join("providers").join(format!("{id}.json"));
    for visible in [public.to_string(), fs::read_to_string(&path).unwrap()] {
        assert!(!visible.contains("only-in-memory"));
        assert!(!visible.contains("startup-secret"));
        assert!(!visible.contains("\"key\""));
    }
    drop(providers);
    let reopened = Providers::open(&dir.0, &app).unwrap();
    assert_eq!(reopened.list()[0]["ready"], false);
    assert!(reopened.apply(&app, Some(&id)).is_err());
    assert!(reopened.replace_key(&id, "non\nvalid".into()).is_err());
    assert!(reopened.replace_key(&id, "reset-secret".into()).is_ok());
    assert!(reopened.apply(&app, Some(&id)).is_ok());
    assert!(reopened.replace_key(&id, String::new()).is_ok());
    assert!(reopened.apply(&app, Some(&id)).is_err());
    fs::write(path, b"not JSON").unwrap();
    let corrupt = Providers::open(&dir.0, &app).unwrap();
    assert!(corrupt.apply(&app, Some(&id)).is_err());
    assert!(corrupt.apply(&app, None).is_ok());
}

#[test]
fn validate_before_persisting_or_connecting() {
    let (_dir, app, providers) = setup();
    let mut incompatible = draft("");
    incompatible.model.streaming = false;
    assert!(providers.save(incompatible).is_err());
    let mut embedded_key = draft("secret-in-path");
    embedded_key.model.endpoint.push_str("/secret-in-path");
    assert!(providers.save(embedded_key).is_err());
    for suffix in ["?api-version=1", "#private", "?token=secret"] {
        let mut draft = draft("");
        draft.model.endpoint.push_str(suffix);
        assert!(providers.save(draft).is_err());
    }
    assert!(providers.list().is_empty());
    let id = providers.save(draft("")).ok().unwrap();
    assert!(providers.apply(&app, Some(&id)).is_ok());
    assert!(providers.replace_key(&id, "other-secret".into()).is_err());
    assert!(providers.get(&id).ok().unwrap().key.is_empty());
    assert!(
        serde_json::from_value::<Draft>(json!({"model":{
            "protocol":"chat","model":"m","endpoint":"https://example.org/?key=abcd"
        }}))
        .is_err()
    );
}

async fn echo(
    Path(protocol): Path<String>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Json<Value> {
    assert!(!req.to_string().contains("private startup instruction"));
    assert!(!req.to_string().contains("secret"));
    assert!(req.get("tools").is_none());
    assert!(req.to_string().contains("Reply with OK."));
    match protocol.as_str() {
        "messages" => {
            assert_eq!(headers["x-api-key"], "probe-secret");
            assert_eq!(req["max_tokens"], 512);
            Json(
                json!({"stop_reason":"end_turn","content":[{"type":"text","text":"private output"}]}),
            )
        }
        "gemini" => {
            assert_eq!(headers["x-goog-api-key"], "probe-secret");
            assert_eq!(req["generationConfig"]["maxOutputTokens"], 512);
            Json(
                json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":"private output"}]}}]}),
            )
        }
        "responses" => {
            assert_eq!(headers["authorization"], "Bearer probe-secret");
            assert_eq!(req["max_output_tokens"], 512);
            assert_eq!(req["store"], false);
            Json(
                json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"private output"}]}]}),
            )
        }
        "chat" => {
            assert!(headers.get("authorization").is_none());
            assert_eq!(req["max_completion_tokens"], 128);
            Json(
                json!({"choices":[{"finish_reason":"stop","message":{"content":"private output"}}]}),
            )
        }
        _ => panic!("unexpected protocol"),
    }
}

#[tokio::test]
async fn probe_sends_only_bounded_plain_text_and_never_exposes_the_reply() {
    let (_dir, _app, providers) = setup();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/{protocol}", post(echo))
        .route(
            "/reject",
            post(|| async {
                (StatusCode::UNAUTHORIZED, "sensitive upstream body").into_response()
            }),
        )
        .route(
            "/redirect",
            post(|| async { axum::response::Redirect::temporary("/chat") }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    for protocol in [
        "chat",
        "responses",
        "messages",
        "gemini",
        "reject",
        "redirect",
    ] {
        let wire = if matches!(protocol, "reject" | "redirect") {
            "chat"
        } else {
            protocol
        };
        let req = serde_json::from_value(json!({
            "model":{"protocol":wire,"model":"test","endpoint":format!("{endpoint}/{protocol}"),
                "web_search":wire=="responses","continuation":wire=="responses",
                "compat":{"output_limit":if wire=="chat" {128} else {32768}}},
            "options":{"search":wire=="responses","max_tokens":if wire=="chat" {128} else {32768}},
            "key":if wire=="chat" {""} else {"probe-secret"},
        }))
        .unwrap();
        let result = providers.probe(req).await;
        if wire == "chat" && wire != protocol {
            let Error(status, message) = result.err().unwrap();
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert!(!message.contains("sensitive"));
        } else {
            let Json(response) = result.ok().unwrap();
            assert_eq!(response["ok"], true);
            assert!(response["latency_ms"].is_number());
            assert!(!response.to_string().contains("private output"));
        }
    }
    server.abort();
    assert!(providers.list().is_empty());
}
