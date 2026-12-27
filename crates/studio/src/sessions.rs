//! Session discovery and control. SQLite owns history. This index keeps only
//! small list entries and the control channels of currently running sessions.
use crate::api::{ApiResult, Error};
use crate::stream::{self, Feed};
use anyhow::{Context, Result};
use axum::http::StatusCode;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use x_agent::{Handle, Snapshot, Status};
use x_app::{Application, Branch, Journal, Session};

const CAPACITY: usize = 8;
type Index = BTreeMap<String, Entry>;
pub struct Studio {
    app: Application,
    pub model: String,
    dir: PathBuf,
    entries: Mutex<Index>,
    slots: Arc<Semaphore>,
    _lock: fs::File,
    pub shutdown: CancellationToken,
}

#[derive(Clone, Serialize)]
pub struct Summary {
    pub id: String,
    title: String,
    pub status: &'static str,
    updated: u64,
    branch: Option<Branch>,
}

struct Entry {
    summary: Summary,
    active: Option<Handle>,
    feed: Option<Feed>,
    failed: bool,
}

fn seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn status(state: &Snapshot, active: bool) -> &'static str {
    let Some(root) = state.agents.get(&1) else {
        return "failed";
    };
    if !active && !state.complete() {
        return "offline";
    }
    match root.status {
        Status::Done(_) => "done",
        Status::Cancelled => "cancelled",
        Status::Failed(_) => "failed",
        _ if root.paused => "paused",
        Status::Waiting => "waiting",
        _ => "running",
    }
}

impl Entry {
    fn summary(&self) -> Summary {
        let mut row = self.summary.clone();
        if let Some(handle) = &self.active {
            let updates = handle.subscribe();
            let current = status(&updates.borrow(), true);
            // Do not advertise follow-up until the previous writer releases
            // the checkpoint lock and plugin shutdown completes.
            row.status = match current {
                "waiting" | "paused" => current,
                _ => "running",
            };
        }
        row
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn row(id: String, state: &Snapshot, updated: u64, branch: Option<Branch>) -> Result<Summary> {
    let root = state.agents.get(&1).context("missing root")?;
    Ok(Summary {
        id,
        title: branch
            .as_ref()
            .map(|b| b.name.clone())
            .unwrap_or_else(|| root.task.chars().take(70).collect()),
        branch,
        status: status(state, false),
        updated,
    })
}

impl Studio {
    pub async fn open(app: Application, model: String, dir: PathBuf) -> Result<Arc<Self>> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".studio.lock"))?;
        lock.try_lock()
            .context("another Studio owns this directory")?;
        let mut entries = Index::new();
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let name = item.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".json.sqlite"))
                .filter(|id| valid_id(id))
            else {
                continue;
            };
            if !item.file_type()?.is_file() {
                continue;
            }
            let updated = seconds(item.metadata()?.modified()?);
            let path = dir.join(format!("{id}.json"));
            let result = async {
                let db = Journal::reader(&path)?;
                let state = db.load().await?;
                row(id.into(), &state, updated, db.branch().await?)
            }
            .await;
            match result {
                Ok(summary) => {
                    entries.insert(
                        id.into(),
                        Entry {
                            summary,
                            active: None,
                            feed: None,
                            failed: false,
                        },
                    );
                }
                Err(e) => eprintln!("skipping unreadable session {id}: {e}"),
            }
        }
        Ok(Arc::new(Self {
            app,
            model,
            entries: Mutex::new(entries),
            dir,
            slots: Arc::new(Semaphore::new(CAPACITY)),
            _lock: lock,
            shutdown: CancellationToken::new(),
        }))
    }

    pub fn path(&self, id: &str) -> ApiResult<PathBuf> {
        if !valid_id(id) {
            return Err(Error::missing());
        }
        Ok(self.dir.join(format!("{id}.json")))
    }

    pub async fn list(&self) -> Vec<Summary> {
        let mut rows: Vec<_> = self
            .entries
            .lock()
            .await
            .values()
            .map(Entry::summary)
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.updated));
        rows
    }

    pub async fn lookup(&self, id: &str) -> ApiResult<(Summary, Option<Handle>, bool)> {
        let entries = self.entries.lock().await;
        let entry = entries.get(id).ok_or_else(Error::missing)?;
        Ok((entry.summary(), entry.active.clone(), entry.failed))
    }

    pub async fn feed(&self, id: &str) -> ApiResult<Option<Feed>> {
        let entries = self.entries.lock().await;
        Ok(entries.get(id).ok_or_else(Error::missing)?.feed.clone())
    }

    pub async fn fork(&self, source: &str, name: &str, answer: Option<u64>) -> ApiResult<String> {
        if self.lookup(source).await?.0.status != "done" {
            return Err(Error(
                StatusCode::CONFLICT,
                "仅已成功完成的会话可以创建分支",
            ));
        }
        let _permit = self
            .slots
            .try_acquire()
            .map_err(|_| Error(StatusCode::TOO_MANY_REQUESTS, "请等待活动会话结束"))?;
        let id = crate::random_hex::<16>()?;
        let dest = self.path(&id)?;
        let state = self
            .app
            .fork(self.path(source)?, &dest, source, name, answer)
            .await
            .map_err(|e| {
                eprintln!("fork {source}: {e}");
                Error(StatusCode::CONFLICT, "无法从这次回答创建分支，请刷新后重试")
            })?;
        let branch = Journal::reader(&dest)?.branch().await?;
        let summary = row(id.clone(), &state, seconds(SystemTime::now()), branch)?;
        self.entries.lock().await.insert(
            id.clone(),
            Entry {
                summary,
                active: None,
                feed: None,
                failed: false,
            },
        );
        Ok(id)
    }

    // Reserve capacity before mounting an MCP server or modifying a checkpoint.
    // The SDK holds a per-file writer lock, including during follow-up.
    pub async fn start<F, Fut>(self: &Arc<Self>, id: String, open: F) -> ApiResult<()>
    where
        F: FnOnce(Application, PathBuf) -> Fut,
        Fut: Future<Output = Result<Session>>,
    {
        let path = self.path(&id)?;
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            Error(
                StatusCode::TOO_MANY_REQUESTS,
                "已有 8 个活动会话，请等待其中一个结束",
            )
        })?;
        if self
            .entries
            .lock()
            .await
            .get(&id)
            .is_some_and(|e| e.active.is_some())
        {
            return Err(Error(StatusCode::CONFLICT, "会话已在运行"));
        }
        let session = open(self.app.clone(), path).await.map_err(|e| {
            eprintln!("session {id}: {e}");
            let hint = match e.to_string().as_str() {
                "step budget exhausted" | "agent token budget exhausted" => {
                    "会话预算已用完，请新建会话"
                }
                "previous answer unavailable in history budget" => {
                    "历史预算无法容纳上一轮回答，请新建会话"
                }
                _ => "无法启动会话，请检查终端中的配置或锁错误",
            };
            Error(StatusCode::CONFLICT, hint)
        })?;
        let handle = session
            .handle()
            .ok_or(Error(StatusCode::CONFLICT, "会话已经结束"))?;
        let branch = self
            .entries
            .lock()
            .await
            .get(&id)
            .and_then(|entry| entry.summary.branch.clone());
        let summary = row(
            id.clone(),
            session.snapshot(),
            seconds(SystemTime::now()),
            branch,
        )?;
        let (owner, feed) = stream::attach(&session)?;
        self.entries.lock().await.insert(
            id.clone(),
            Entry {
                summary,
                active: Some(handle),
                feed: Some(feed),
                failed: false,
            },
        );
        let this = self.clone();
        tokio::spawn(async move {
            // A panic in a session must also retire its handle.
            let result = tokio::spawn(session.run()).await;
            let mut entries = this.entries.lock().await;
            if let Some(entry) = entries.get_mut(&id) {
                entry.active = None;
                entry.feed = None;
                entry.summary.updated = seconds(SystemTime::now());
                match result {
                    Ok(Ok(state)) => entry.summary.status = status(&state, false),
                    other => {
                        if let Ok(Err(e)) = other {
                            eprintln!("session {id}: {e}");
                        }
                        entry.failed = true;
                        entry.summary.status = "offline";
                    }
                }
            }
            drop(owner);
            drop(permit);
        });
        Ok(())
    }

    pub async fn stop(&self) {
        // Close idle mailboxes. Running turns may finish and save checkpoints.
        for entry in self.entries.lock().await.values_mut() {
            entry.active = None;
        }
        let _drained = self.slots.acquire_many(CAPACITY as u32).await;
    }
}
