//! Disposable offline Chat endpoint. Only the model is simulated. Delegation,
//! scoped file reads, SSE parsing, snapshots and the journal all run normally.
use anyhow::Result;
use axum::{
    Json, Router,
    response::{Sse, sse::Event},
    routing::post,
};
use futures_util::{Stream, stream};
use serde_json::{Value, json};
use std::{convert::Infallible, fs, path::PathBuf, time::Duration};
use tokio::net::TcpListener;
use x_app::Config;

pub struct Demo(pub PathBuf);
impl Drop for Demo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Demo {
    pub async fn open() -> Result<(Self, Config)> {
        let path = std::env::temp_dir().join(format!("x-studio-{}", crate::random_hex::<16>()?));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        let demo = Self(path);
        let notes = demo.0.join("release.txt");
        fs::write(
            &notes,
            "上线前先在预发布环境验证关键路径。\n保留上一个可用版本并验证回滚。\n",
        )?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let endpoint = format!("http://{}/chat", listener.local_addr()?);
        let config = serde_json::from_value(json!({
            "model":{"protocol":"chat","model":"团队演示","endpoint":endpoint,"tools":true,"streaming":true},
            "options":{"stream":true}, "instructions":"Run the local release rehearsal.",
            "delegate":true, "roles":{"worker":{"allow":["workspace_read"]}},
            "allow":["workspace_read"],"workspace":{"files":{"release":notes}},
            "limits":{"agents":8,"depth":2,"parallel":3,"steps":48}
        }))?;
        tokio::spawn(async move {
            let router = Router::new().route("/chat", post(reply));
            let _ = axum::serve(listener, router).await;
        });
        Ok((demo, config))
    }
}

fn call(name: &str, args: Value) -> Value {
    json!({"tool_calls":[{"index":0,"id":name,"type":"function","function":{
        "name":name, "arguments":args.to_string()
    }}]})
}

fn response(messages: &[Value]) -> Value {
    let users: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| serde_json::from_str(m["content"].as_str()?).ok())
        .collect();
    let Some(agent) = users.last() else {
        return json!({"content":"缺少任务"});
    };
    if agent["role"] == "worker" {
        if let Some(tool) = messages.last().filter(|m| m["role"] == "tool") {
            let data: Value = serde_json::from_str(tool["content"].as_str().unwrap_or_default())
                .unwrap_or_default();
            return json!({"content":data["lines"][0].as_str().unwrap_or("已读取演示文档")});
        }
        let line = if agent["task"] == "验证发布" {
            1
        } else {
            2
        };
        return call(
            "workspace_read",
            json!({"file":"release","start":line,"end":line}),
        );
    }
    if users.len() == 1 {
        return call("delegate", json!({"tasks":["验证发布","验证回滚"]}));
    }
    let mut notes = vec![];
    let mut questions = vec![];
    for item in agent["inbox"].as_array().into_iter().flatten() {
        if let Some(text) = item["Child"][1]["Done"].as_str() {
            notes.push(text);
        }
        if let Some(text) = item["User"].as_str() {
            questions.push(text);
        }
    }
    let mut answer = String::from("**本地团队演示**\n\n");
    for note in notes {
        answer.push_str(&format!("- {note}\n"));
    }
    if !questions.is_empty() {
        answer.push_str("收到补充消息「");
        answer.extend(questions.join(" ").chars().take(240));
        answer.push_str("」。\n");
    }
    answer.push_str("\n这是模拟模型的回复。可以打开 Agent 拓扑和工具时间线，或从此回答创建分支。");
    json!({"content":answer})
}

async fn reply(Json(body): Json<Value>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let output = response(
        body["messages"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    );
    let mut frames = Vec::new();
    let reason = if let Some(text) = output["content"].as_str() {
        for part in text.chars().collect::<Vec<_>>().chunks(3) {
            frames.push(json!({"delta":{"content":part.iter().collect::<String>()}}));
        }
        "stop"
    } else {
        frames.push(json!({"delta":output}));
        "tool_calls"
    };
    frames.push(json!({"delta":{},"finish_reason":reason}));
    let lines = frames
        .into_iter()
        .map(|v| json!({"choices":[v]}).to_string())
        .chain(std::iter::once("[DONE]".into()));
    Sse::new(stream::unfold(lines, |mut lines| async move {
        let line = lines.next()?;
        tokio::time::sleep(Duration::from_millis(65)).await;
        Some((Ok(Event::default().data(line)), lines))
    }))
}
