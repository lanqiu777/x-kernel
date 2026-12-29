//! Whole-exchange context selection and per-agent accounting.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use x_model::{Request, Usage};

/// Host limits for fitting context, bounding tool results and admitting generations.
#[derive(Clone, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    /// Byte budget for the newest complete history suffix and optional excerpts.
    pub history_bytes: usize,
    /// Local JSON budget for the active request and its selected history.
    pub request_bytes: usize,
    /// Maximum serialized tool result before replacement by an omission marker.
    pub tool_bytes: usize,
    /// Per-agent admission limit checked against settled usage.
    pub token_limit: Option<u64>,
    /// Maximum settled and reserved tokens across every agent in a journal.
    pub session_token_limit: Option<u64>,
    /// Admission limit in millionths of a US dollar.
    pub session_cost_limit_microusd: Option<u64>,
    /// Operator estimate held for each outstanding request when limits apply.
    pub reserve_tokens: u64,
    /// Optional exact provider/model prices.
    pub rates: Vec<crate::Rate>,
    /// Space reserved for extracts of evicted exchanges. Zero disables extracts.
    pub summary_bytes: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            history_bytes: 256 * 1024,
            request_bytes: 1024 * 1024,
            tool_bytes: 64 * 1024,
            token_limit: None,
            session_token_limit: None,
            session_cost_limit_microusd: None,
            reserve_tokens: 0,
            rates: vec![],
            summary_bytes: 0,
        }
    }
}

impl Policy {
    /// Reject inconsistent byte limits, prices and reservation settings before dispatch.
    pub fn validate(&self) -> Result<()> {
        self.validate_budget()?;
        ensure!(
            self.summary_bytes == 0
                || (128..=self.history_bytes.min(65536)).contains(&self.summary_bytes),
            "summary_bytes outside history budget"
        );
        ensure!(
            self.history_bytes <= self.request_bytes
                && (128..=self.request_bytes).contains(&self.tool_bytes)
                && self.token_limit != Some(0),
            "inconsistent context budgets"
        );
        Ok(())
    }
    /// Return a small omission marker when a serialized tool result exceeds its allowance.
    pub fn bound(&self, value: Value) -> Result<Value> {
        let size = serde_json::to_vec(&value)?.len();
        Ok(if size > self.tool_bytes {
            json!({"omitted":true,"bytes":size,"reason":"tool result exceeds limit"})
        } else {
            value
        })
    }

    fn active(&self, req: &Request) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(&(
            &req.instructions,
            &req.prompt,
            &req.tools,
            &req.options,
            &req.turns,
        ))?;
        ensure!(
            bytes.len() <= self.request_bytes,
            "active request exceeds context budget"
        );
        Ok(bytes)
    }
    pub(crate) fn remaining(&self, req: &Request) -> Result<usize> {
        Ok(self.request_bytes - self.active(req)?.len())
    }

    /// Only previous exchanges may be evicted. Current inputs and paired
    /// results are mandatory. The size is a local JSON budget, not wire bytes.
    pub fn prepare(&self, profile: &str, req: &mut Request) -> Result<String> {
        let active = self.active(req)?;
        let mut remaining = self.request_bytes - active.len();
        let mut keep = 0;
        let mut key = Sha256::new();
        key.update(profile.as_bytes());
        key.update(active);
        for exchange in req.history.iter().rev() {
            let raw = serde_json::to_vec(exchange)?;
            if raw.len() > remaining {
                break;
            }
            remaining -= raw.len();
            keep += 1;
            key.update(raw);
        }
        req.history.drain(..req.history.len() - keep);
        Ok(format!("{:x}", key.finalize()))
    }
}

/// Diagnostics for one fitted context. No user or model text is recorded.
#[derive(Default, Serialize, Deserialize, Copy, Clone, Debug)]
pub struct ContextStats {
    /// Number of prior exchanges replayed intact.
    pub retained: usize,
    /// Number excluded from intact replay, including compressed ones.
    pub omitted: usize,
    /// Number represented by short excerpts.
    pub compressed: usize,
    /// Added bytes charged to the local JSON budget.
    pub summary_bytes: usize,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Accounting {
    calls: u64,
    tokens: u64,
    unmetered: u64,
}
impl Accounting {
    pub fn check(&self, p: &Policy) -> Result<()> {
        if let Some(limit) = p.token_limit {
            ensure!(self.unmetered == 0, "provider did not report token usage");
            ensure!(self.tokens < limit, "agent token budget exhausted");
        }
        Ok(())
    }
    pub fn record(&mut self, u: Usage) {
        self.calls = self.calls.saturating_add(1);
        let measured = u.total.or_else(|| Some(u.input?.saturating_add(u.output?)));
        if let Some(n) = measured {
            self.tokens = self.tokens.saturating_add(n);
        } else {
            self.unmetered = self.unmetered.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x_model::{Exchange, Protocol, Reply};

    #[test]
    fn active_turn_is_mandatory_and_history_is_a_suffix() -> Result<()> {
        let p = Policy {
            request_bytes: 512,
            ..Default::default()
        };
        let mut r = Request::default();
        for prompt in ["x".repeat(500), "new".into()] {
            r.history.push(Exchange::new(
                prompt,
                vec![],
                Reply::text(Protocol::Chat, "ok".into()),
            )?);
        }
        let first = p.prepare("model", &mut r)?;
        assert_eq!(r.history.len(), 1);
        assert_eq!(r.history[0].prompt(), "new");
        assert_ne!(first, p.prepare("changed", &mut r)?);
        r.prompt = "x".repeat(600);
        assert!(p.prepare("model", &mut r).is_err());
        Ok(())
    }
    #[test]
    fn usage_never_counts_overlapping_counters_twice() {
        let mut a = Accounting::default();
        let p = Policy {
            token_limit: Some(6),
            ..Default::default()
        };
        a.record(Usage {
            total: Some(5),
            output: Some(5),
            ..Default::default()
        });
        assert!(a.check(&p).is_ok());
        a.record(Usage {
            input: Some(0),
            output: Some(1),
            ..Default::default()
        });
        assert!(a.check(&p).is_err());
        let mut missing = Accounting::default();
        missing.record(Usage::default());
        assert!(missing.check(&p).is_err());
    }
}
