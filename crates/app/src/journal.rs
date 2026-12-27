//! Per-run SQLite sidecar. No DB lock is held across a model or tool call.
mod branching;
pub use branching::Branch;

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use x_agent::{Checkpoint, JsonFile, Message, Snapshot, Status};
use x_model::Exchange;
mod timeline;
pub(crate) use timeline::Site;
pub use timeline::ToolSpan;

/// Visible root conversation. Does not expose peer messages, tool output
/// records, private model state, provider diagnostics or system instructions.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ChatMessage {
    pub role: String,
    pub text: String,
}

impl ChatMessage {
    fn user(text: &str) -> Self {
        Self {
            role: "user".into(),
            text: text.into(),
        }
    }
    fn assistant(text: &str) -> Self {
        Self {
            role: "assistant".into(),
            text: text.into(),
        }
    }
    fn from_user(message: &Message) -> Option<Self> {
        if let Message::User(text) = message {
            Some(Self::user(text))
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub struct Journal(Arc<Mutex<Connection>>);

/// Stable call location, independent of scheduler order and provider ids.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    pub agent: u64,
    pub turn: u64,
}

impl Journal {
    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    pub fn reader(checkpoint: &Path) -> Result<Self> {
        let mut path = checkpoint.as_os_str().to_owned();
        path.push(".sqlite");
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.pragma_update(None, "trusted_schema", "OFF")?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(version == 1, "unsupported journal version");
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    pub fn open(checkpoint: &Path, create: bool) -> Result<Self> {
        let mut path = checkpoint.as_os_str().to_owned();
        path.push(".sqlite");
        if create {
            let mut f = std::fs::OpenOptions::new();
            f.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                f.mode(0o600);
            }
            f.open(&path)
                .context("session already exists or cannot create private sidecar")?;
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Self::init(db)
    }

    fn init(db: Connection) -> Result<Self> {
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!((0..=1).contains(&version), "unsupported journal version");
        db.execute_batch(
            "
        PRAGMA synchronous=FULL;
        PRAGMA trusted_schema=OFF;
        BEGIN;
        CREATE TABLE IF NOT EXISTS state(id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS records(
          agent INTEGER, turn INTEGER, slot TEXT, identity TEXT NOT NULL, body TEXT,
          PRIMARY KEY(agent,turn,slot));
        CREATE TABLE IF NOT EXISTS events(
          seq INTEGER PRIMARY KEY, agent INTEGER, turn INTEGER,
          kind TEXT NOT NULL, at INTEGER DEFAULT(unixepoch()));
        CREATE TABLE IF NOT EXISTS branch(
          id INTEGER PRIMARY KEY CHECK(id=1), parent TEXT NOT NULL,
          name TEXT NOT NULL, answer INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS fork_points(
          answer INTEGER PRIMARY KEY, body TEXT NOT NULL,
          event_seq INTEGER NOT NULL, span_id INTEGER NOT NULL);
        PRAGMA user_version=1;
        COMMIT;",
        )?;
        timeline::init(&db)?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    async fn with<R: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Connection) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let db = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = db
                .lock()
                .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
            op(&mut guard)
        })
        .await?
    }

    pub async fn load(&self) -> Result<Snapshot> {
        self.with(|db| {
            let state: String =
                db.query_row("SELECT body FROM state WHERE id=1", [], |r| r.get(0))?;
            Ok(serde_json::from_str(&state)?)
        })
        .await
    }

    /// Read one consistent view of user submissions and committed root answers.
    /// Only follow-up boundaries are archived. Never read raw exchanges, which
    /// may include superseded answers, model reasoning or tool parameters.
    pub async fn conversation(&self) -> Result<Vec<ChatMessage>> {
        self.with(|db| {
            let tx = db.transaction()?;
            let raw: String =
                tx.query_row("SELECT body FROM state WHERE id=1", [], |r| r.get(0))?;
            let state: Snapshot = serde_json::from_str(&raw)?;
            let root = state.agents.get(&1).context("missing root")?;
            let mut messages = vec![ChatMessage::user(&root.task)];
            let mut cursor = 0;
            let mut stmt = tx.prepare(
                "SELECT body FROM records WHERE agent=1 AND slot='public_reply' ORDER BY turn",
            )?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                let (end, text): (usize, String) = serde_json::from_str(&row?)?;
                let span = root
                    .history
                    .get(cursor..end)
                    .context("invalid conversation boundary")?;
                messages.extend(span.iter().filter_map(ChatMessage::from_user));
                messages.push(ChatMessage::assistant(&text));
                cursor = end;
            }
            messages.extend(
                root.history[cursor..]
                    .iter()
                    .chain(&root.inbox)
                    .filter_map(ChatMessage::from_user),
            );
            if let Status::Done(answer) = &root.status {
                messages.push(ChatMessage::assistant(answer));
            }
            Ok(messages)
        })
        .await
    }

    /// Deliberately excludes prompt, parameters, user content and native replies.
    pub async fn trace(&self) -> Result<Vec<String>> {
        self.with(|db| {
            let mut stmt = db.prepare("SELECT seq,agent,turn,kind,at FROM events ORDER BY seq")?;
            Ok(stmt
                .query_map([], |r| {
                    Ok(serde_json::json!({
                        "seq":r.get::<_,i64>(0)?,"agent":r.get::<_,i64>(1)?,
                        "turn":r.get::<_,i64>(2)?,"event":r.get::<_,String>(3)?,
                        "time":r.get::<_,i64>(4)?
                    })
                    .to_string())
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    // An interrupted external call has an unknown outcome. It must never
    // automatically be repeated, even if the reissued plan looks identical.
    async fn claim(&self, s: Step, site: Site, identity: String) -> Result<Option<String>> {
        let slot = site.slot();
        self.with(move |db| {
            let tx = db.transaction()?;
            let row: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT identity, body FROM records WHERE agent=? AND turn=? AND slot=?",
                    params![s.agent, s.turn, slot],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((before, data)) = row {
                ensure!(before == identity, "recovery conflict at {s:?} {slot}");
                return Ok(Some(data.with_context(|| {
                    format!("unresolved external call at {s:?} {slot}, reconcile before continuing")
                })?));
            }
            tx.execute(
                "INSERT INTO records VALUES(?,?,?,?,NULL)",
                params![s.agent, s.turn, slot, identity],
            )?;
            tx.execute(
                "INSERT INTO events(agent,turn,kind) VALUES(?,?,?)",
                params![s.agent, s.turn, format!("{slot}.started")],
            )?;
            site.start(&tx, s)?;
            tx.commit()?;
            Ok(None)
        })
        .await
    }

    async fn finish(&self, s: Step, site: Site, body: String) -> Result<()> {
        let slot = site.slot();
        self.with(move |db| {
            let tx = db.transaction()?;
            let rows = tx.execute(
                "UPDATE records SET body=? WHERE agent=? AND turn=? AND slot=? AND body IS NULL",
                params![body, s.agent, s.turn, slot],
            )?;
            ensure!(rows == 1, "unexpected settlement");
            site.end(&tx, s, "completed")?;
            tx.execute(
                "INSERT INTO events(agent,turn,kind) VALUES(?,?,?)",
                params![s.agent, s.turn, format!("{slot}.finished")],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn once<T, F>(
        &self,
        s: Step,
        site: Site,
        identity: String,
        work: F,
    ) -> Result<T>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
        F: std::future::Future<Output = Result<T>>,
    {
        if let Some(saved) = self.claim(s, site.clone(), identity).await? {
            return Ok(serde_json::from_str(&saved)?);
        }
        let result = match work.await {
            Ok(result) => result,
            Err(error) => {
                // Keep the private claim unresolved even for a known local
                // failure. A remote side effect may already have occurred.
                if matches!(site, Site::Tool { .. }) {
                    self.with(move |db| site.end(db, s, "failed")).await?;
                }
                return Err(error);
            }
        };
        self.finish(s, site, serde_json::to_string(&result)?)
            .await?;
        Ok(result)
    }

    pub(crate) async fn remember(
        &self,
        step: Step,
        exchange: Exchange,
        team: Option<(usize, String)>,
    ) -> Result<()> {
        let body = serde_json::to_string(&exchange)?;
        // Local commit, no external operation. A retry must match this entry.
        self.with(move |db| {
            let tx = db.transaction()?;
            let rows = tx.execute(
                "INSERT INTO records VALUES(?,?,'exchange','',?)
                 ON CONFLICT(agent,turn,slot) DO UPDATE SET body=excluded.body
                 WHERE body=excluded.body",
                params![step.agent, step.turn, body],
            )?;
            ensure!(rows == 1, "conflicting exchange at {step:?}");
            if let Some((round, name)) = team {
                timeline::submitted(&tx, step, round, &name)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Select complete exchanges from newest to oldest. Never cut a tool
    /// request away from its corresponding result.
    pub(crate) async fn history(&self, step: Step, limit: usize) -> Result<Vec<Exchange>> {
        self.with(move |db| {
            let mut stmt = db.prepare(
                "SELECT body FROM records WHERE agent=? AND turn<? AND slot='exchange'
                 ORDER BY turn DESC",
            )?;
            let mut out = vec![];
            let mut budget = limit;
            let rows = stmt.query_map(params![step.agent, step.turn], |r| r.get::<_, String>(0))?;
            for row in rows {
                let raw = row?;
                if raw.len() > budget {
                    break;
                }
                budget -= raw.len();
                out.push(serde_json::from_str(&raw)?);
            }
            out.reverse();
            Ok(out)
        })
        .await
    }
}

pub struct Durable {
    pub journal: Journal,
    pub snapshot: JsonFile,
}

#[async_trait]
impl Checkpoint for Durable {
    async fn save(&self, state: &Snapshot) -> Result<()> {
        self.persist(state, None).await
    }
}

impl Durable {
    /// Preserve the previous public response at the exact boundary where its
    /// Done status is replaced by the next user message.
    pub(crate) async fn save_follow_up(
        &self,
        state: &Snapshot,
        reply: (usize, String),
    ) -> Result<()> {
        let turn = state.agents.get(&1).context("missing root")?.turns;
        self.persist(state, Some((turn, serde_json::to_string(&reply)?)))
            .await
    }
    async fn persist(&self, state: &Snapshot, archive: Option<(u64, String)>) -> Result<()> {
        let json = serde_json::to_string(state)?;
        let steps = state.steps;
        self.journal
            .with(move |db| {
                let tx = db.transaction()?;
                if let Some((turn, body)) = archive {
                    branching::archive(&tx)?;
                    tx.execute(
                        "INSERT INTO records VALUES(1,?,'public_reply','',?)",
                        params![turn, body],
                    )?;
                }
                tx.execute("INSERT OR REPLACE INTO state VALUES(1,?)", [json])?;
                tx.execute(
                    "INSERT INTO events(agent,turn,kind) VALUES(0,?,'checkpoint')",
                    [steps],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        // SQLite is authoritative. The JSON snapshot is a portable user view.
        self.snapshot.save(state).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn settled_results_are_replayed_but_unknown_effects_are_not() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("x-journal-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("run");
        let s = Step { agent: 1, turn: 0 };
        let db = Journal::open(&path, true)?;
        let tool = |index| Site::Tool {
            round: 0,
            index,
            name: "echo".into(),
        };
        let run = || db.once(s, tool(0), "sensitive".into(), async { Ok(42) });
        assert_eq!(run().await?, 42);
        db.claim(s, tool(1), "sensitive".into()).await?;
        drop(db);
        let reopened = Journal::open(&path, false)?;
        let cached: i32 = reopened
            .once(s, tool(0), "sensitive".into(), async {
                panic!("double execution")
            })
            .await?;
        assert_eq!(cached, 42);
        assert!(
            reopened
                .once::<i32, _>(s, tool(1), "sensitive".into(), async {
                    panic!("unknown execution")
                })
                .await
                .is_err()
        );
        assert!(
            reopened
                .once::<i32, _>(s, tool(0), "changed".into(), async {
                    panic!("plan changed")
                })
                .await
                .is_err()
        );
        assert!(!reopened.trace().await?.join("").contains("sensitive"));
        let spans = reopened.timeline().await?;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].status, "completed");
        assert_eq!(spans[1].status, "interrupted");
        assert_eq!(Journal::reader(&path)?.timeline().await?, spans);
        drop(reopened);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
