//! The browser never receives a serialized Snapshot, raw error, provider
//! envelope, checkpoint path, or credentials.
use crate::sessions::Studio;
use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use x_agent::{AgentInfo, Control, Status};
use x_app::Journal;

pub struct Error(pub StatusCode, pub &'static str);
pub type ApiResult<T> = Result<T, Error>;
type Reply = ApiResult<Json<Value>>;
type Input<T> = Result<Json<T>, JsonRejection>;
type App = State<Arc<Studio>>;

impl Error {
    pub fn missing() -> Self {
        Self(StatusCode::NOT_FOUND, "未找到会话")
    }
    pub fn invalid() -> Self {
        Self(StatusCode::BAD_REQUEST, "请检查请求字段和消息长度")
    }
    fn closed() -> Self {
        Self(StatusCode::CONFLICT, "当前状态不支持此操作，请刷新后重试")
    }
}
impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        eprintln!("studio: {e}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "读取会话失败，请查看终端日志",
        )
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct New {
    text: String,
    workspace: Option<String>,
    provider: Option<String>,
    tool_mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Send,
    Pause,
    Resume,
    Cancel,
    Restore,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    action: Action,
    agent: Option<u64>,
    text: Option<String>,
}

fn check(text: String) -> ApiResult<String> {
    if text.trim().is_empty() || text.len() > 65536 {
        return Err(Error::invalid());
    }
    Ok(text)
}

pub async fn list(State(s): App) -> Reply {
    let sessions = s.office.annotate(s.list().await).await?;
    Ok(Json(
        json!({"model":s.model,"sessions":sessions,"setup":s.setup,"session_tools":s.session_tools,
        "tool_modes":s.tool_modes(),"profile_tools":s.profile_tools(),
        "profile_tool_capable":s.apps["default"].config().model.tools,
        "workspaces":s.apps.keys().collect::<Vec<_>>() }),
    ))
}

pub async fn create(State(s): App, input: Input<New>) -> Reply {
    let Json(payload) = input.map_err(|_| Error::invalid())?;
    let text = check(payload.text)?;
    let id = crate::random_hex::<16>()?;
    let choice = crate::sessions::Selection {
        workspace: payload.workspace.unwrap_or_else(|| "default".into()),
        provider: payload.provider.unwrap_or_else(|| "default".into()),
        mode: payload
            .tool_mode
            .unwrap_or_else(|| s.tool_modes()[0].into()),
    };
    s.start(id.clone(), Some(choice), move |app, path| async move {
        app.session(path, &text).await
    })
    .await?;
    Ok(Json(json!({"id":id})))
}

pub async fn detail(State(s): App, Path(id): Path<String>) -> Reply {
    let (summary, _, failed) = s.lookup(&id).await?;
    let summary = s
        .office
        .annotate(vec![summary])
        .await?
        .pop()
        .ok_or_else(Error::missing)?;
    let db = Journal::reader(&s.path(&id)?)?;
    let snapshot = db.load().await?;
    let agents: Vec<_> = snapshot.agents.values().map(AgentInfo::from).collect();
    let tokens = snapshot
        .agents
        .values()
        .map(|a| a.memory["tokens"].as_u64().unwrap_or_default())
        .fold(0u64, u64::saturating_add);
    let error = if failed {
        Some("本次运行中断，请查看服务终端日志。")
    } else if let Some(Status::Failed(message)) = snapshot.agents.get(&1).map(|a| &a.status) {
        Some(failure_hint(message))
    } else {
        None
    };
    let mut result = serde_json::to_value(summary).expect("serializable summary");
    if result["status"] == "done" {
        result["fork_points"] = json!(db.fork_points().await?);
    }
    result["messages"] = json!(db.conversation().await?);
    result["agents"] = json!(agents);
    result["tokens"] = json!(tokens);
    result["error"] = json!(error);
    Ok(Json(result))
}

fn failure_hint(message: &str) -> &'static str {
    if message.contains("session token budget exhausted") {
        "会话 Token 预算不足，无法预留下一次调用。"
    } else if message.contains("session cost budget exhausted") {
        "会话费用预算不足，无法预留下一次调用。"
    } else if message.contains("unknown session") || message.contains("missing prior session meter")
    {
        "缺少历史用量或价格信息，已停止新的计费请求。"
    } else if message.contains("HTTP 401") {
        "模型服务拒绝认证。请检查服务端的 API Key。"
    } else if message.contains("HTTP 402") {
        "请检查模型账户余额。"
    } else if message.contains("HTTP 429") {
        "模型请求受限，请稍后新建会话。"
    } else if message.contains("unresolved external call") {
        "外部调用结果未知。请先核对调用记录，系统未自动重发。"
    } else if message.contains("request to model service") {
        "无法连接模型服务，请检查服务地址和网络。"
    } else {
        "运行失败，请检查本地会话记录。"
    }
}

pub async fn mtrace(State(s): App, Path(id): Path<String>) -> Reply {
    let (_, active, _) = s.lookup(&id).await?;
    let mut calls = Journal::reader(&s.path(&id)?)?.mtrace().await?;
    if active.is_none() {
        for call in &mut calls {
            if call.status == "running" {
                call.status = "interrupted".into();
            }
        }
    }
    Ok(Json(json!(calls)))
}

pub async fn schedule(State(s): App, Path(id): Path<String>) -> Reply {
    s.lookup(&id).await?;
    Ok(Json(Value::Array(
        Journal::reader(&s.path(&id)?)?.schedule().await?,
    )))
}

pub async fn trace(State(s): App, Path(id): Path<String>) -> Reply {
    s.lookup(&id).await?;
    let rows = Journal::reader(&s.path(&id)?)?.trace().await?;
    let events: Vec<Value> = rows
        .iter()
        .map(|line| serde_json::from_str(line))
        .collect::<Result<_, _>>()
        .map_err(anyhow::Error::from)?;
    Ok(Json(Value::Array(events)))
}

pub async fn control(State(s): App, Path(id): Path<String>, input: Input<Command>) -> Reply {
    let Json(cmd) = input.map_err(|_| Error::invalid())?;
    let agent = cmd.agent.unwrap_or(1);
    let (summary, handle, _) = s.lookup(&id).await?;
    match (handle, cmd.action) {
        (None, Action::Restore) if summary.status == "offline" && agent == 1 => {
            s.start(id.clone(), None, |app, path| async move {
                app.resume(path).await
            })
            .await?;
        }
        (None, Action::Send) if summary.status == "done" && agent == 1 => {
            let text = check(cmd.text.ok_or_else(Error::invalid)?)?;
            s.start(id.clone(), None, move |app, path| async move {
                app.follow_up(path, &text).await
            })
            .await?;
        }
        (Some(handle), action) => {
            let command = match action {
                Action::Send => Control::User(agent, check(cmd.text.ok_or_else(Error::invalid)?)?),
                Action::Pause => Control::Pause(agent),
                Action::Resume => Control::Resume(agent),
                Action::Cancel => Control::Cancel(agent),
                Action::Restore => return Err(Error::closed()),
            };
            handle.send(command).await.map_err(|_| Error::closed())?;
        }
        _ => return Err(Error::closed()),
    }
    Ok(Json(json!({"id":id})))
}

// Keep the manual in sync with the checkout without requiring a JS rebuild.
// Page names are compile-time constants, never paths supplied by a browser.
pub async fn manual() -> Json<Value> {
    macro_rules! chapters {
        ($($name:literal),+ $(,)?) => {
            Json(json!([$({
                "name": $name,
                "body": include_str!(concat!("../../../docs/wiki/", $name, ".md"))
            }),+]))
        };
    }
    chapters!(
        "Home",
        "Architecture",
        "Kernel",
        "Runtime",
        "Model",
        "Extensions",
        "Sessions",
        "Persistence",
        "Studio",
        "Maintenance",
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fork {
    name: String,
    answer: Option<u64>,
}

pub async fn fork(State(s): App, Path(id): Path<String>, input: Input<Fork>) -> Reply {
    let Json(cmd) = input.map_err(|_| Error::invalid())?;
    let name = cmd.name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.contains(char::is_control)
        || cmd.answer == Some(0)
    {
        return Err(Error::invalid());
    }
    let branch = s.fork(&id, name, cmd.answer).await?;
    Ok(Json(json!({"id":branch})))
}

pub async fn tools(State(s): App, Path(id): Path<String>) -> Reply {
    let (_, active, _) = s.lookup(&id).await?;
    let mut spans = Journal::reader(&s.path(&id)?)?.timeline().await?;
    if active.is_none() {
        for span in &mut spans {
            if span.status == "running" {
                span.status = "interrupted".into();
            }
        }
    }
    Ok(Json(json!(spans)))
}
