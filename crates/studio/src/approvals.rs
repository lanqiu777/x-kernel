//! Operator-selected, root-only capabilities for interactive chat sessions.
//! Keep the proposal being reviewed immutable through approval and dispatch.
mod commands;
mod files;
mod queue;

use crate::{
    api::{ApiResult, Error},
    sessions::Studio,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use x_kernel::{Scope, async_trait};
use x_tools::{Registry, Spec, Tool};

pub struct Reviews {
    root: Arc<files::Root>,
    commands: commands::Commands,
    queue: queue::Queue,
    writes: Arc<Mutex<()>>,
}

#[derive(Clone, Serialize)]
struct Preview {
    tool: &'static str,
    path: String,
    before: Option<String>,
    after: Option<String>,
    command: Option<String>,
    argv: Option<Vec<String>>,
    custom: bool,
}

impl Reviews {
    pub fn open(
        root: &std::path::Path,
        dir: &std::path::Path,
        config: Option<&std::path::Path>,
    ) -> Result<Arc<Self>> {
        let commands = commands::load(config, root, dir)?;
        let mut root = files::Root::open(root, dir)?;
        root.fingerprint
            .push_str(&serde_json::to_string(&commands)?);
        Ok(Arc::new(Self {
            root: Arc::new(root),
            commands,
            queue: Default::default(),
            writes: Default::default(),
        }))
    }
    pub fn fingerprint(&self) -> &str {
        &self.root.fingerprint
    }

    pub fn attach(
        self: &Arc<Self>,
        session: &x_app::Session,
        owner: &Scope,
        id: &str,
        stop: CancellationToken,
    ) -> Result<()> {
        let registry = session
            .generation()
            .context("missing generation")?
            .service::<Registry>()?;
        let mut grants: Vec<_> = registry.list().into_iter().map(|s| s.name).collect();
        let names: Vec<_> = self.commands.keys().collect();
        for (name, description, properties, required) in [
            (
                "text_read",
                "Ask the operator to share a relative UTF-8 file up to 24 KiB. Never request secrets.",
                json!({"path":{"type":"string"}}),
                json!(["path"]),
            ),
            (
                "text_write",
                "Propose complete UTF-8 content up to 24 KiB to create or replace a relative file. Existing parent directory required.",
                json!({"path":{"type":"string"},"content":{"type":"string"}}),
                json!(["path", "content"]),
            ),
            (
                "run_command",
                "Ask the operator to run a fixed local command with a relative text file as stdin. No arguments or shell.",
                json!({"path":{"type":"string"},"command":{"type":"string","enum":names}}),
                json!(["path", "command"]),
            ),
        ] {
            let spec = Spec {
                name: name.into(),
                description: description.into(),
                schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
            };
            registry.register(
                owner,
                spec,
                Arc::new(Reviewed {
                    reviews: self.clone(),
                    session: id.to_string(),
                    name,
                    stop: stop.clone(),
                }),
            )?;
            grants.push(name.into());
        }
        registry.permit(grants);
        Ok(())
    }
}

struct Reviewed {
    reviews: Arc<Reviews>,
    session: String,
    name: &'static str,
    stop: CancellationToken,
}

#[async_trait]
impl Tool for Reviewed {
    fn root_only(&self) -> bool {
        true
    }
    fn invocation_timeout(&self) -> Duration {
        Duration::from_secs(185)
    }
    async fn call(&self, input: Value) -> Result<Value> {
        // A rejected request is a settled tool result. There is no new
        // approval on replay and no provider-visible local error detail.
        Ok(self.propose(input).await.unwrap_or_else(|_| {
            json!({"status":"unavailable","reason":"Request outside policy or file unavailable"})
        }))
    }
}

impl Reviewed {
    async fn propose(&self, input: Value) -> Result<Value> {
        let path = input["path"].as_str().context("missing path")?.to_owned();
        let content = input["content"].as_str();
        let command = input["command"].as_str();
        if let Some(body) = content {
            files::check_text(body)?;
        }
        let root = self.reviews.root.clone();
        let read_path = path.clone();
        let old = tokio::task::spawn_blocking(move || root.read(&read_path)).await??;
        ensure!(old.text.is_some() || content.is_some(), "missing file");
        let argv = command
            .map(|name| self.reviews.commands.get(name).context("unknown command"))
            .transpose()?;
        let preview = Preview {
            tool: self.name,
            path: path.clone(),
            before: old.text.clone(),
            after: content.map(String::from),
            command: command.map(String::from),
            argv: argv.map(|recipe| recipe.argv.clone()),
            custom: command.is_some_and(commands::custom),
        };
        let mut lease = match self
            .reviews
            .queue
            .request(self.session.clone(), preview, &self.stop)
            .await?
        {
            Ok(lease) => lease,
            Err(status) => return Ok(json!({"status":status})),
        };
        lease.finish("failed");
        let value = if let Some(content) = content {
            let bytes = content.len();
            let body = content.to_string();
            let reviews = self.reviews.clone();
            let stop = self.stop.clone();
            let published = tokio::task::spawn_blocking(move || {
                let _guard = reviews.writes.lock().unwrap();
                ensure!(!stop.is_cancelled(), "stopping");
                reviews.root.replace(&path, &old, &body)
            })
            .await?;
            if published.is_err() {
                return Ok(
                    json!({"status":"failed","reason":"File changed or could not be written"}),
                );
            }
            json!({"status":"written","bytes":bytes})
        } else if let Some(command) = argv {
            let stdout =
                commands::run(command, old.text.as_deref().context("missing text")?).await?;
            json!({"status":"completed","stdout":stdout})
        } else {
            json!({"status":"read","content":old.text})
        };
        lease.finish("completed");
        Ok(value)
    }
}

pub fn routes() -> Router<Arc<Studio>> {
    Router::new()
        .route("/api/sessions/{id}/approvals", get(list))
        .route("/api/sessions/{id}/approvals/{key}", post(decide))
}
type App = State<Arc<Studio>>;

async fn list(State(studio): App, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    studio.lookup(&id).await?;
    let reviews = studio.reviews.as_ref().ok_or_else(Error::missing)?;
    Ok(Json(reviews.queue.view(&id)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
    allow: bool,
}

async fn decide(
    State(studio): App,
    Path((id, key)): Path<(String, String)>,
    body: Result<Json<Verdict>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let Json(verdict) = body.map_err(|_| Error::invalid())?;
    let reviews = studio.reviews.as_ref().ok_or_else(Error::missing)?;
    reviews.queue.answer(&id, &key, verdict.allow)?;
    Ok(Json(json!({"accepted":true})))
}
