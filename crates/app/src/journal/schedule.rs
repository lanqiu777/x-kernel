//! Decision rows share the snapshot transaction. A fork copies the same
//! checkpoint prefix, so its first dispatch can link back to the source run.
use super::Journal;
use anyhow::Result;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize)]
struct Cause {
    id: i64,
    agent: u64,
    turn: u64,
    trace_id: String,
    span_id: String,
    kind: String,
}
use x_agent::Decision;
use x_telemetry::Run;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS schedule(
        id INTEGER PRIMARY KEY, checkpoint INTEGER NOT NULL, agent INTEGER NOT NULL,
        kind TEXT NOT NULL, body TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS schedule_actor ON schedule(agent,kind,id);",
    )?;
    Ok(())
}

// Only consume edges since this recipient was last dispatched. A peer can
// receive messages mid-call. Such messages must point to its *next* turn.
fn predecessors(db: &Connection, agent: u64) -> Result<Vec<Cause>> {
    let mut stmt = db.prepare_cached(
        "SELECT id, agent, json_extract(body,'$.turn'),json_extract(body,'$.trace_id'),
         json_extract(body,'$.span_id'),kind FROM schedule
         WHERE id >= coalesce((SELECT max(id) FROM schedule WHERE agent=?1
             AND kind IN ('dispatch','replay')),0)
         AND (agent=?1 OR EXISTS (SELECT 1 FROM json_each(body,'$.targets') WHERE value=?1))
         ORDER BY id",
    )?;
    let mut causes = std::collections::BTreeMap::new();
    let rows = stmt.query_map([agent], |r| {
        Ok(Cause {
            id: r.get(0)?,
            agent: r.get(1)?,
            turn: r.get(2)?,
            trace_id: r.get(3)?,
            span_id: r.get(4)?,
            kind: r.get(5)?,
        })
    })?;
    for row in rows {
        let cause = row?;
        // Keep the final outcome if both it and its dispatch were recorded.
        causes.insert((cause.trace_id.clone(), cause.span_id.clone()), cause);
    }
    let mut causes: Vec<_> = causes.into_values().collect();
    causes.sort_by_key(|c| c.id);
    Ok(causes)
}

pub(super) fn append(
    db: &Connection,
    run: &Run,
    events: Vec<Decision>,
    active: usize,
    ready: usize,
) -> Result<()> {
    let checkpoint = db.last_insert_rowid();
    for event in events {
        let Decision {
            kind,
            agent,
            turn,
            inbox,
            ..
        } = event;
        let dispatch = matches!(kind, "dispatch" | "replay");
        let causes = if dispatch {
            predecessors(db, agent)?
        } else {
            vec![]
        };
        if dispatch {
            let links = causes
                .iter()
                .map(|c| (c.trace_id.clone(), c.span_id.clone()))
                .collect::<Vec<_>>();
            run.dispatch(agent, turn, &links);
        }
        let settle = event.elapsed_ms.is_some() || kind == "aborted";
        let failed = matches!(kind, "aborted" | "failed" | "timeout");
        let span = run.decision(agent, turn, kind, inbox, settle, failed);
        let mut row = serde_json::to_value(event)?;
        row["trace_id"] = json!(run.trace_id());
        row["span_id"] = json!(span);
        row["causes"] = json!(causes);
        row["active"] = json!(active);
        row["ready"] = json!(ready);
        db.execute(
            "INSERT INTO schedule(checkpoint,agent,kind,body) VALUES(?,?,?,?)",
            params![checkpoint, agent, kind, row.to_string()],
        )?;
    }
    Ok(())
}

impl Journal {
    /// Return committed scheduler decisions and direct causal links in order.
    /// Legacy journals contain no such evidence and yield an empty list.
    pub async fn schedule(&self) -> Result<Vec<Value>> {
        self.with(|db| {
            if !db.table_exists(None, "schedule")? {
                return Ok(vec![]);
            }
            let mut stmt = db.prepare(
                "SELECT s.id,s.checkpoint,e.at,s.body FROM schedule s
                 JOIN events e ON e.seq=s.checkpoint ORDER BY s.id",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = vec![];
            while let Some(r) = rows.next()? {
                let mut row: Value = serde_json::from_str(&r.get::<_, String>(3)?)?;
                row["id"] = json!(r.get::<_, i64>(0)?);
                row["checkpoint"] = json!(r.get::<_, i64>(1)?);
                row["time"] = json!(r.get::<_, i64>(2)?);
                out.push(row);
            }
            Ok(out)
        })
        .await
    }
}
