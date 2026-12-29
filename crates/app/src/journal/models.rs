//! Diagnostics are a projection, never input to recovery. Old sidecars with
//! only an event log remain readable without a write or migration.
use super::Journal;
use anyhow::Result;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// One logical generation including any provider-internal retries. Timings
/// use Unix milliseconds except first_token_ms, which is monotonic latency.
/// Summary, when explicitly requested, is private to the root Studio viewer.
#[derive(Serialize, Deserialize)]
pub struct ModelSpan {
    /// W3C identifier shared by spans of this execution.
    pub trace_id: String,
    /// W3C identifier for this generation.
    pub span_id: String,
    /// Team member that requested the generation.
    pub agent: u64,
    /// Zero-based scheduler step for the member.
    pub turn: u64,
    /// Zero-based generation position in that step.
    pub round: usize,
    /// Deployment's configured model identifier.
    pub model: String,
    /// Provider preset identifier, independent of endpoint URL.
    pub provider: String,
    /// Wire protocol label for this deployment.
    pub protocol: String,
    /// Whether streaming output was requested.
    pub stream: bool,
    /// Optional reasoning effort sent to the deployment.
    pub effort: Option<String>,
    /// Whether hosted search was requested.
    pub search: bool,
    /// Local tool names advertised to the model for this call.
    pub tools: Vec<String>,
    /// Unix timestamp immediately before dispatch, in milliseconds.
    pub started_ms: u64,
    /// Unix timestamp at settlement, absent while active or interrupted.
    pub finished_ms: Option<u64>,
    /// Elapsed milliseconds before the first nonempty streamed answer fragment.
    pub first_token_ms: Option<u64>,
    /// Running, completed, failed or interrupted.
    pub status: String,
    /// Redacted error category when the generation failed.
    pub error: Option<String>,
    /// Provider counters, retaining missing values and overlapping subsets.
    pub usage: x_model::Usage,
    /// Opt-in provider display text for the root member, omitted from CLI diagnostics.
    pub summary: Option<String>,
    /// Estimated price in millionths of a US dollar. Absent without complete rates and usage.
    pub cost_microusd: Option<u64>,
    /// Shared token admission limit at dispatch.
    pub session_token_limit: Option<u64>,
    /// Shared cost admission limit at dispatch, in microdollars.
    pub session_cost_limit_microusd: Option<u64>,
    /// Intact and compressed context counts for this request.
    #[serde(default)]
    pub context: crate::ContextStats,
}

pub(super) fn init(db: &Connection) -> Result<()> {
    // Opening a new writer requires the session lock. A previous writer
    // cannot still be issuing requests against this sidecar.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_spans(
        id INTEGER PRIMARY KEY, agent INTEGER, turn INTEGER, round INTEGER,
        body TEXT NOT NULL, UNIQUE(agent,turn,round));
        UPDATE model_spans SET body=json_set(body,'$.status','interrupted')
        WHERE json_extract(body,'$.status')='running';",
    )?;
    Ok(())
}

impl Journal {
    pub(crate) fn run(&self) -> &x_telemetry::Run {
        self.1.get_or_init(Default::default)
    }

    pub(crate) async fn record_model(&self, row: &ModelSpan) -> Result<()> {
        let (agent, turn, round) = (row.agent, row.turn, row.round);
        let body = serde_json::to_string(row)?;
        self.with(move |db| {
            db.execute(
                "INSERT INTO model_spans(agent,turn,round,body) VALUES(?,?,?,?)
                ON CONFLICT(agent,turn,round) DO UPDATE SET body=excluded.body",
                params![agent, turn, round, body],
            )?;
            Ok(())
        })
        .await
    }

    /// Calls in dispatch order, excluding credentials, prompts, endpoint,
    /// provider payloads, tool arguments and results.
    pub async fn mtrace(&self) -> Result<Vec<ModelSpan>> {
        self.with(|db| {
            let tx = db.transaction()?;
            if !tx.table_exists(None, "model_spans")? {
                return Ok(vec![]);
            }
            let mut stmt = tx.prepare("SELECT body FROM model_spans ORDER BY id")?;
            let mut rows: Vec<ModelSpan> = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .map(|body| Ok(serde_json::from_str(&body?)?))
                .collect::<Result<_>>()?;
            if rows.iter().any(|row| row.status == "running")
                && let Some(active) = super::timeline::active_agents(&tx)?
            {
                for row in &mut rows {
                    if row.status == "running" && !active.contains_key(&row.agent) {
                        row.status = "interrupted".into();
                    }
                }
            }
            Ok(rows)
        })
        .await
    }
}
