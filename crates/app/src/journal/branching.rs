//! A branch is a new journal containing only the selected answer's prefix.
//! Never copy the whole DB and delete future rows: SQLite could retain their
//! contents on free pages. Locks cover the entire read and publish operation.
use super::Journal;
use crate::{
    Application,
    execution::{Lease, sidecar},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use std::{
    fs,
    path::{Path, PathBuf},
};
use x_agent::{Snapshot, Status};

/// Provenance of a durable branch. `parent` is an opaque label, never a path.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Branch {
    /// Opaque label supplied by the host for the source session.
    pub parent: String,
    /// Display name chosen for the new branch.
    pub name: String,
    /// One-based ordinal among visible assistant answers, not scheduler turns.
    pub answer: u64,
}

fn next_answer(db: &Connection) -> Result<u64> {
    Ok(db.query_row(
        "SELECT count(*)+1 FROM records WHERE agent=1 AND slot='public_reply'",
        [],
        |r| r.get(0),
    )?)
}

fn max_span(db: &Connection) -> Result<i64> {
    if db.table_exists(None, "tool_spans")? {
        Ok(
            db.query_row("SELECT coalesce(max(id),0) FROM tool_spans", [], |r| {
                r.get(0)
            })?,
        )
    } else {
        Ok(0)
    }
}

/// Called before replacing the previous Done snapshot, in the same transaction
/// as the public answer boundary and the new user message.
pub(super) fn archive(tx: &Transaction<'_>) -> Result<()> {
    let n = tx.execute(
        "INSERT INTO fork_points SELECT ?,body,(SELECT coalesce(max(seq),0) FROM events),?
         FROM state WHERE id=1",
        params![next_answer(tx)?, max_span(tx)?],
    )?;
    ensure!(n == 1, "missing previous snapshot");
    Ok(())
}

fn can_fork(state: &Snapshot) -> bool {
    state.complete()
        && state.in_flight.is_empty()
        && state
            .agents
            .get(&1)
            .is_some_and(|root| matches!(root.status, Status::Done(_)))
}

fn completed(body: &str) -> Result<Snapshot> {
    let state: Snapshot = serde_json::from_str(body)?;
    ensure!(
        can_fork(&state),
        "only successful, idle sessions can branch"
    );
    Ok(state)
}

impl Journal {
    /// Original sessions and legacy journals have no parent.
    pub async fn branch(&self) -> Result<Option<Branch>> {
        self.with(|db| {
            if !db.table_exists(None, "branch")? {
                return Ok(None);
            }
            Ok(db
                .query_row(
                    "SELECT parent,name,answer FROM branch WHERE id=1",
                    [],
                    |r| {
                        Ok(Branch {
                            parent: r.get(0)?,
                            name: r.get(1)?,
                            answer: r.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    /// Legacy answers without a durable boundary cannot safely be reconstructed.
    pub async fn fork_points(&self) -> Result<Vec<u64>> {
        self.with(|db| {
            let tx = db.transaction()?;
            let body: String =
                tx.query_row("SELECT body FROM state WHERE id=1", [], |r| r.get(0))?;
            if !can_fork(&serde_json::from_str(&body)?) {
                return Ok(vec![]);
            }
            let mut points = Vec::new();
            if tx.table_exists(None, "fork_points")? {
                let mut query = tx.prepare("SELECT answer FROM fork_points ORDER BY answer")?;
                points = query
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
            }
            points.push(next_answer(&tx)?);
            Ok(points)
        })
        .await
    }
}

impl Application {
    /// Create an independent, completed checkpoint. No plugins are mounted, no
    /// external calls are replayed, and all agent budgets are retained as of the
    /// selected answer. Use follow_up on the destination to continue it.
    ///
    /// Pass an opaque source ID as `parent`, not a filesystem path. The
    /// destination directory must support hard links for no-replace publication.
    pub async fn fork(
        &self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        parent: &str,
        name: &str,
        answer: Option<u64>,
    ) -> Result<Snapshot> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 80 && !name.contains(char::is_control),
            "invalid branch name"
        );
        ensure!(
            !parent.is_empty()
                && parent.len() <= 128
                && parent
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "invalid parent id"
        );
        let src = Lease::acquire(source.as_ref()).await?;
        ensure!(src.has_db, "branch requires a session database");
        let destination = destination.as_ref().to_owned();
        let dst = Lease::acquire(&destination).await?;
        dst.ensure_new().await?;
        let input = Journal::reader(source.as_ref())?;
        let (name, parent) = (name.to_owned(), parent.to_owned());
        input
            .with(move |db| {
                // Keep both writer leases in this blocking task even if its caller disconnects.
                let _leases = (src, dst);
                let tx = db.transaction()?;
                let current: String =
                    tx.query_row("SELECT body FROM state WHERE id=1", [], |r| r.get(0))?;
                let head = completed(&current)?;
                let latest = next_answer(&tx)?;
                let answer = answer.unwrap_or(latest);
                let point = if answer == latest {
                    Point {
                        state: head,
                        event_seq: tx.query_row(
                            "SELECT coalesce(max(seq),0) FROM events",
                            [],
                            |r| r.get(0),
                        )?,
                        span_id: max_span(&tx)?,
                    }
                } else {
                    ensure!(
                        answer > 0 && answer < latest && tx.table_exists(None, "fork_points")?,
                        "answer unavailable for branching"
                    );
                    let (body, event_seq, span_id): (String, i64, i64) = tx
                        .query_row(
                            "SELECT body,event_seq,span_id FROM fork_points WHERE answer=?",
                            [answer],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                        .context("answer unavailable for branching")?;
                    Point {
                        state: completed(&body)?,
                        event_seq,
                        span_id,
                    }
                };
                point.publish(
                    &tx,
                    &destination,
                    Branch {
                        parent,
                        name,
                        answer,
                    },
                )?;
                Ok(point.state)
            })
            .await
    }
}

struct Point {
    state: Snapshot,
    event_seq: i64,
    span_id: i64,
}

// Copy one row at a time, without attaching or writing to the source. All
// identifiers and predicates below are fixed by the journal implementation.
fn copy(
    src: &Connection,
    dst: &Connection,
    table: &str,
    filter: &str,
    args: impl rusqlite::Params,
) -> Result<()> {
    let mut select = src.prepare_cached(&format!("SELECT * FROM {table} WHERE {filter}"))?;
    let count = select.column_count();
    let placeholders = vec!["?"; count].join(",");
    let mut insert = dst.prepare_cached(&format!("INSERT INTO {table} VALUES({placeholders})"))?;
    let mut rows = select.query(args)?;
    while let Some(row) = rows.next()? {
        let values = (0..count)
            .map(|i| row.get_ref(i).map(rusqlite::types::ToSqlOutput::Borrowed))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        insert.execute(params_from_iter(values))?;
    }
    Ok(())
}

impl Point {
    fn write(&self, src: &Connection, path: &Path, branch: Branch) -> Result<()> {
        let journal = Journal::open(path, true)?;
        let mut db = journal
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
        let dst = db.transaction()?;
        let models = src.table_exists(None, "model_spans")?;
        for agent in self.state.agents.values() {
            // Root turn N is its next dispatch and its superseded public reply.
            // Terminal children never run again, including a cancelled last call.
            let limit = agent.turns.saturating_add(u64::from(agent.id != 1));
            copy(
                src,
                &dst,
                "records",
                "agent=? AND turn<?",
                params![agent.id, limit],
            )?;
            if models {
                copy(
                    src,
                    &dst,
                    "model_spans",
                    "agent=? AND turn<?",
                    params![agent.id, limit],
                )?;
            }
        }
        copy(src, &dst, "events", "seq<=?", [self.event_seq])?;
        if src.table_exists(None, "schedule")? {
            copy(src, &dst, "schedule", "checkpoint<=?", [self.event_seq])?;
        }
        if self.span_id > 0 {
            copy(src, &dst, "tool_spans", "id<=?", [self.span_id])?;
        }
        if src.table_exists(None, "fork_points")? {
            copy(src, &dst, "fork_points", "answer<?", [branch.answer])?;
        }
        ensure!(
            next_answer(&dst)? == branch.answer,
            "inconsistent answer boundary"
        );
        let body = serde_json::to_string(&self.state)?;
        dst.execute("INSERT INTO state VALUES(1,?)", [&body])?;
        dst.execute(
            "INSERT INTO branch VALUES(1,?,?,?)",
            params![branch.parent, branch.name, branch.answer],
        )?;
        dst.commit()?;
        let mut output = fs::File::options();
        output.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            output.mode(0o600);
        }
        let mut file = output.open(path)?;
        std::io::Write::write_all(&mut file, body.as_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    fn publish(&self, src: &Connection, path: &Path, branch: Branch) -> Result<()> {
        let staging = PathBuf::from(sidecar(path, &format!(".{}.fork", std::process::id())));
        let mut dir = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&staging)?;
        let result = (|| -> Result<()> {
            let staged = staging.join("branch");
            self.write(src, &staged, branch)?;
            // Hard links publish complete files without replacing an existing
            // path. Publish the authoritative DB last, after closing SQLite.
            fs::hard_link(&staged, path)?;
            if let Err(error) = fs::hard_link(sidecar(&staged, ".sqlite"), sidecar(path, ".sqlite"))
            {
                fs::remove_file(path)?;
                return Err(error.into());
            }
            Ok(())
        })();
        let _ = fs::remove_dir_all(&staging);
        result
    }
}
