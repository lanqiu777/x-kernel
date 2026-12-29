//! Public tool spans share the transaction of the private claim/settlement.
//! Neither the replay identity nor a tool's payload is needed to read them.
use super::{Journal, Step};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// A single driver invocation. Turn and round are zero-based. Times are Unix
/// milliseconds. A team action is submitted, not necessarily committed by Team.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolSpan {
    /// Journal sequence number in dispatch order.
    pub id: u64,
    /// Member that issued the invocation.
    pub agent: u64,
    /// Zero-based scheduler step for this member.
    pub turn: u64,
    /// Model round that supplied the tool call.
    pub round: u64,
    /// Registered tool, team operation or skill loader.
    pub name: String,
    /// One of `tool`, `skill` or `team`.
    pub kind: String,
    /// Execution status. Team operations report submission separately from scheduler completion.
    pub status: String,
    /// Start of the invocation in Unix milliseconds.
    pub started_ms: u64,
    /// Settlement time in Unix milliseconds, absent for live or interrupted invocations.
    pub finished_ms: Option<u64>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(super) fn init(db: &Connection) -> Result<()> {
    // Called by the exclusive writer, never by Journal::reader. A previous
    // writer may have disappeared before a cancellation was persisted.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS tool_spans (
           id INTEGER PRIMARY KEY, agent INTEGER NOT NULL, turn INTEGER NOT NULL,
           slot TEXT NOT NULL, round INTEGER NOT NULL, name TEXT NOT NULL,
           kind TEXT NOT NULL, status TEXT NOT NULL, started_ms INTEGER NOT NULL,
           finished_ms INTEGER, UNIQUE(agent,turn,slot));
         UPDATE tool_spans SET status='interrupted' WHERE status='running';",
    )?;
    Ok(())
}

#[derive(Clone)]
pub(crate) enum Site {
    Model(usize),
    Tool {
        round: usize,
        index: usize,
        name: String,
    },
}

impl Site {
    // These strings are also persisted replay keys. Never use provider call IDs.
    pub(super) fn slot(&self) -> String {
        match self {
            Self::Model(round) => format!("model.{round}"),
            Self::Tool { round, index, .. } => format!("tool.{round}.{index}"),
        }
    }

    pub(super) fn start(&self, db: &Connection, step: Step) -> Result<()> {
        if let Self::Tool { round, name, .. } = self {
            let kind = if name == crate::library::READ {
                "skill"
            } else {
                "tool"
            };
            db.execute(
                "INSERT INTO tool_spans(agent,turn,slot,round,name,kind,status,started_ms)
                 VALUES (?,?,?,?,?,?,'running',?)",
                params![
                    step.agent,
                    step.turn,
                    self.slot(),
                    round,
                    name,
                    kind,
                    now_ms()
                ],
            )?;
        }
        Ok(())
    }

    pub(super) fn end(&self, db: &Connection, step: Step, status: &str) -> Result<()> {
        if matches!(self, Self::Tool { .. }) {
            db.execute(
                "UPDATE tool_spans SET status=?, finished_ms=max(started_ms,?)
                 WHERE agent=? AND turn=? AND slot=?",
                params![status, now_ms(), step.agent, step.turn, self.slot()],
            )?;
        }
        Ok(())
    }
}

pub(super) fn submitted(db: &Connection, step: Step, round: usize, name: &str) -> Result<()> {
    let ts = now_ms();
    // Team actions are mutually exclusive with normal tools in an exchange.
    // A replay must not change the original timestamp or create another row.
    db.execute(
        "INSERT INTO tool_spans(agent,turn,slot,round,name,kind,status,started_ms,finished_ms)
         VALUES (?,?,'team',?,?,'team','submitted',?,?)
         ON CONFLICT(agent,turn,slot) DO NOTHING",
        params![step.agent, step.turn, round, name, ts, ts],
    )?;
    Ok(())
}

/// A single snapshot is shared with the spans read in this transaction.
pub(super) fn active_agents(tx: &Connection) -> Result<Option<BTreeMap<u64, usize>>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT coalesce(json_extract(body, '$.in_flight'), '{}') FROM state WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(Into::into)
}

impl Journal {
    /// Ordered by dispatch, even for concurrent agents. Legacy journals have
    /// no public spans; never reconstruct them from sensitive call identities.
    pub async fn timeline(&self) -> Result<Vec<ToolSpan>> {
        self.with(|db| {
            let tx = db.transaction()?;
            if !tx.table_exists(None, "tool_spans")? {
                return Ok(Vec::new());
            }
            let mut stmt = tx.prepare(
                "SELECT id,agent,turn,round,name,kind,status,started_ms,finished_ms
                 FROM tool_spans ORDER BY id",
            )?;
            let mut spans = stmt
                .query_map([], |r| {
                    Ok(ToolSpan {
                        id: r.get(0)?,
                        agent: r.get(1)?,
                        turn: r.get(2)?,
                        round: r.get(3)?,
                        name: r.get(4)?,
                        kind: r.get(5)?,
                        status: r.get(6)?,
                        started_ms: r.get(7)?,
                        finished_ms: r.get(8)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            // A cancelled future may never see a response. The stored
            // reservation is authoritative until the next writer starts.
            if spans.iter().any(|span| span.status == "running")
                && let Some(active) = active_agents(&tx)?
            {
                for span in &mut spans {
                    if span.status == "running" && !active.contains_key(&span.agent) {
                        span.status = "interrupted".into();
                    }
                }
            }
            Ok(spans)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use x_agent::Snapshot;

    fn tool(name: &str, index: usize) -> Site {
        Site::Tool {
            round: 1,
            name: name.into(),
            index,
        }
    }

    #[tokio::test]
    async fn invocation_and_outcome_are_visible_without_exposing_payloads() -> Result<()> {
        let db = Journal::memory()?;
        let step = Step { agent: 2, turn: 3 };
        let key = "private-request";
        db.once(step, Site::Model(0), key.into(), async {
            Ok("private-model".to_owned())
        })
        .await?;
        db.once(step, tool("stats__summarize", 0), key.into(), async {
            let pending = db.timeline().await?;
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].status, "running");
            assert_eq!(pending[0].finished_ms, None);
            Ok("private-result".to_owned())
        })
        .await?;
        let failure = db
            .once::<(), _>(step, tool(crate::library::READ, 1), key.into(), async {
                bail!("private-error")
            })
            .await;
        assert!(failure.is_err());
        let spans = db.timeline().await?;
        assert_eq!(spans.len(), 2);
        let first = &spans[0];
        assert_eq!((first.agent, first.turn, first.round), (2, 3, 1));
        assert_eq!(first.kind, "tool");
        assert_eq!(first.name, "stats__summarize");
        assert_eq!(first.status, "completed");
        assert!(first.finished_ms.unwrap() >= first.started_ms);
        assert_eq!(spans[1].kind, "skill");
        assert_eq!(spans[1].status, "failed");
        assert!(spans[1].finished_ms.is_some());
        assert!(!serde_json::to_string(&spans)?.contains("private"));
        assert!(!db.trace().await?.join("").contains("stats__summarize"));
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_removes_a_live_reservation_without_fabricating_an_end_time() -> Result<()>
    {
        let db = Journal::memory()?;
        let step = Step { agent: 1, turn: 0 };
        db.claim(step, tool("echo", 0), "identity".into()).await?;
        let mut state = Snapshot::new("hello");
        let save = |value: String| {
            db.with(move |conn| {
                conn.execute("INSERT OR REPLACE INTO state VALUES(1,?)", [value])?;
                Ok(())
            })
        };
        state.in_flight.insert(1, 0);
        save(serde_json::to_string(&state)?).await?;
        assert_eq!(db.timeline().await?[0].status, "running");
        state.in_flight.clear();
        state.agents.get_mut(&1).unwrap().status = x_agent::Status::Cancelled;
        save(serde_json::to_string(&state)?).await?;
        let spans = db.timeline().await?;
        assert_eq!(spans[0].status, "interrupted");
        assert_eq!(spans[0].finished_ms, None);
        Ok(())
    }

    #[tokio::test]
    async fn legacy_read_does_not_migrate_or_decode_private_records() -> Result<()> {
        let db = Journal::memory()?;
        db.with(|conn| {
            conn.execute_batch(
                "DROP TABLE tool_spans;
                INSERT INTO records VALUES(1,0,'tool.0.0','private','private');",
            )?;
            Ok(())
        })
        .await?;
        assert!(db.timeline().await?.is_empty());
        assert!(
            !db.with(|conn| Ok(conn.table_exists(None, "tool_spans")?))
                .await?
        );
        Ok(())
    }
}
