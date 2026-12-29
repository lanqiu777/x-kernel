//! Studio owns the cross-session graph. Each node is still an independent
//! Application/Session with a separate scheduler, journal and model context.
mod store;
mod tools;
pub use store::Office;
pub use tools::attach;

use crate::{
    api::{ApiResult, Error},
    sessions::Studio,
};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use x_app::Application;

#[derive(Clone, Serialize, PartialEq)]
pub struct Binding {
    pub workspace: String,
    pub provider: String,
    pub model: String,
    pub tool_mode: String,
    #[serde(skip)]
    signature: String,
}

impl Binding {
    /// Reviewed sessions cannot silently move to another directory after restart.
    #[cfg(unix)]
    pub fn bind_review_root(&mut self, root: &str) {
        self.signature = format!("{:x}", Sha256::digest(format!("{}:{root}", self.signature)));
    }
    pub fn new(app: &Application, workspace: String, provider: String) -> Result<Self> {
        let cfg = app.config();
        let data = serde_json::to_vec(&(
            app.workspace_fingerprint()?,
            &cfg.model,
            &cfg.options,
            &cfg.worker,
        ))?;
        Ok(Self {
            workspace,
            provider,
            model: cfg.model.model.clone(),
            tool_mode: "profile".into(),
            signature: format!("{:x}", Sha256::digest(data)),
        })
    }
}

#[derive(Serialize)]
pub struct Mail {
    id: String,
    from: String,
    to: String,
    text: String,
    created: i64,
    origin: String,
    status: String,
}

type App = State<Arc<Studio>>;
type Input<T> = Result<Json<T>, JsonRejection>;
type Reply = ApiResult<Json<Value>>;

pub fn routes() -> Router<Arc<Studio>> {
    Router::new()
        .route("/api/sessions/{id}/lead", post(assign))
        .route("/api/sessions/{id}/mail", get(messages).post(send))
        .route("/api/sessions/{id}/mail/{mail}", post(decide))
}

// Null means detach. A missing field must not detach by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    lead: Value,
}

async fn assign(State(s): App, Path(id): Path<String>, input: Input<Assignment>) -> Reply {
    let Json(body) = input.map_err(|_| Error::invalid())?;
    let lead: Option<String> = serde_json::from_value(body.lead).map_err(|_| Error::invalid())?;
    s.lookup(&id).await?;
    if let Some(parent) = &lead {
        s.lookup(parent).await?;
    }
    if !s.office.assign(id.clone(), lead).await? {
        return Err(Error(StatusCode::CONFLICT, "不能将自己或下级会话设为上级"));
    }
    Ok(Json(json!({"id":id})))
}

async fn messages(State(s): App, Path(id): Path<String>) -> ApiResult<Json<Vec<Mail>>> {
    s.lookup(&id).await?;
    Ok(Json(s.office.messages(id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    to: String,
    text: String,
}

fn valid(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 16 * 1024
}

async fn send(State(s): App, Path(from): Path<String>, input: Input<Envelope>) -> Reply {
    let Json(Envelope { to, text }) = input.map_err(|_| Error::invalid())?;
    if from == to || !valid(&text) {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "请选择其他会话，消息限 16 KiB 且不能为空",
        ));
    }
    s.lookup(&from).await?;
    s.lookup(&to).await?;
    let id = s
        .office
        .enqueue(from, to, text, false)
        .await?
        .ok_or(Error(StatusCode::CONFLICT, "收件箱已满，请先处理待收消息"))?;
    Ok(Json(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    action: Action,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Accept,
    Dismiss,
}

async fn decide(
    State(s): App,
    Path((id, mail)): Path<(String, String)>,
    input: Input<Decision>,
) -> Reply {
    let Json(body) = input.map_err(|_| Error::invalid())?;
    let dismiss = matches!(body.action, Action::Dismiss);
    let (summary, handle, _) = s.lookup(&id).await?;
    if !dismiss && handle.is_none() && summary.status != "done" {
        return Err(Error(
            StatusCode::CONFLICT,
            "请先恢复会话，失败或取消的会话无法接收消息",
        ));
    }
    let (from, origin, text) = s
        .office
        .claim(id.clone(), mail.clone(), dismiss)
        .await?
        .ok_or(Error(StatusCode::CONFLICT, "消息不存在或已处理"))?;
    if !dismiss {
        let text = format!("[跨会话消息 · {origin} · 来源 {from} · 编号 {mail}]\n{text}");
        if let Some(h) = handle {
            // An ACK is sent only after saving the inbox. A closed channel can
            // mean a lost ACK. Keep uncertain rather than resending on restart.
            h.send(x_agent::Control::User(1, text))
                .await
                .map_err(|_| Error(StatusCode::CONFLICT, "送达状态未知，请核对会话记录"))?;
        } else {
            let marker = x_agent::Message::User(text.clone());
            let result = s
                .start(id.clone(), None, move |app, path| async move {
                    app.follow_up(path, &text).await
                })
                .await;
            if let Err(e) = result {
                // The SQLite commit may have succeeded before a portable
                // snapshot export failed. Never make that message retryable.
                let snapshot = x_app::Journal::reader(&s.path(&id)?)?.load().await?;
                if let Some(root) = snapshot.agents.get(&1) {
                    let saved = root.inbox.contains(&marker) || root.history.contains(&marker);
                    s.office.settle(mail, saved).await?;
                }
                return Err(e);
            }
        }
        s.office.settle(mail, true).await?;
    }
    Ok(Json(json!({"id":id})))
}
