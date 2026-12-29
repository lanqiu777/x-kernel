//! Deterministic, local extracts. Only prior user/answer text may be quoted.
//! Extracts stay in the user channel and are never fed back into journaled prompts.
use super::{Exchange, Journal, Step};
use crate::{ContextStats, Policy};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use x_model::{Profile, Request};

const EXCERPTS: usize = 16;

fn clip(value: &str, bytes: usize) -> &str {
    &value[..value.floor_char_boundary(bytes)]
}

fn extract(exchange: &Exchange, bytes: usize) -> Result<Value> {
    let prompt: Value = serde_json::from_str(exchange.prompt())?;
    let user = prompt["inbox"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find_map(|msg| msg["User"].as_str()))
        .or_else(|| prompt["task"].as_str())
        .unwrap_or("");
    let answer = exchange.reply().map_or("", |reply| reply.text.as_str());
    Ok(
        json!({"user":clip(user,bytes),"answer":clip(answer,bytes),"tool_rounds":exchange.turns().len()}),
    )
}

fn summarize(prompt: &mut String, prior: &[Exchange], cap: usize) -> Result<(usize, usize)> {
    let base = serde_json::to_vec(prompt)?.len();
    let mut body: Value = serde_json::from_str(prompt)?;
    let mut excerpts = vec![];
    let mut used = 0;
    for exchange in prior {
        let mut fits = false;
        // Prefer useful excerpts over a larger number of tiny fragments.
        for bytes in [384, 192, 96, 48, 24, 12] {
            excerpts.insert(0, extract(exchange, bytes)?);
            body["history_excerpts"] = json!(excerpts);
            let candidate = serde_json::to_string(&body)?;
            let cost = serde_json::to_vec(&candidate)?.len().saturating_sub(base);
            if cost <= cap {
                *prompt = candidate;
                used = cost;
                fits = true;
                break;
            }
            excerpts.remove(0);
        }
        if !fits {
            break;
        }
    }
    Ok((excerpts.len(), used))
}

impl Journal {
    /// Fit the newest complete suffix, then fill the residual budget with
    /// bounded excerpts. Validate origin even for exchanges being summarized.
    pub(crate) async fn render_context(
        &self,
        step: Step,
        policy: &Policy,
        profile: Option<&Profile>,
        req: &mut Request,
    ) -> Result<ContextStats> {
        let capacity = policy.history_bytes.min(policy.remaining(req)?);
        let reserve = policy.summary_bytes.min(capacity);
        let Window {
            mut full,
            older,
            total,
            remaining,
        } = self
            .with(move |db| window(db, step, capacity, reserve))
            .await?;
        full.reverse();
        req.history = full;
        let mut stats = ContextStats {
            retained: req.history.len(),
            omitted: total - req.history.len(),
            ..Default::default()
        };
        if !older.is_empty() && remaining > 0 {
            let deployment = profile.context("compression requires a deployment identity")?;
            let check = Request {
                history: older,
                options: req.options.clone(),
                ..Default::default()
            };
            deployment.negotiate(&check)?;
            (stats.compressed, stats.summary_bytes) =
                summarize(&mut req.prompt, &check.history, reserve.min(remaining))?;
        }
        Ok(stats)
    }
}

struct Window {
    full: Vec<Exchange>,
    older: Vec<Exchange>,
    total: usize,
    remaining: usize,
}

fn window(db: &Connection, step: Step, capacity: usize, reserve: usize) -> Result<Window> {
    let total: usize = db.query_row(
        "SELECT count(*) FROM records WHERE agent=? AND turn<? AND slot='exchange'",
        params![step.agent, step.turn],
        |row| row.get(0),
    )?;
    let mut stmt = db.prepare(
        "SELECT body FROM records WHERE agent=? AND turn<? AND slot='exchange' ORDER BY turn DESC",
    )?;
    let mut rows = stmt.query(params![step.agent, step.turn])?;
    let mut full = vec![];
    let mut older = vec![];
    let mut remaining = capacity;
    while let Some(row) = rows.next()? {
        let raw: &str = row.get_ref(0)?.as_str()?;
        if raw.len() <= remaining && older.is_empty() {
            remaining -= raw.len();
            full.push(serde_json::from_str::<Exchange>(raw)?);
        } else if reserve == 0 || older.len() >= EXCERPTS {
            break;
        } else {
            older.push(serde_json::from_str::<Exchange>(raw)?);
        }
    }
    // Keep at least the newest full exchange if it fits. When the
    // suffix fills the window, trade older whole turns for extracts.
    if !older.is_empty() {
        while full.len() > 1 && remaining < reserve {
            let last = full.pop().expect("suffix not empty");
            remaining += serde_json::to_vec(&last)?.len();
            older.insert(0, last);
            older.truncate(EXCERPTS);
        }
    }
    Ok(Window {
        full,
        older,
        total,
        remaining,
    })
}
