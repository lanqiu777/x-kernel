//! Integer model pricing and team-wide admission. The private meter row
//! shares the claim/settlement transaction and follows normal fork boundaries.
use crate::{Policy, journal::Step};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use x_model::{Profile, Provider, Usage};

/// Operator-supplied price in micro-US dollars per million tokens.
/// Provider plus exact model identifier select a single rate card.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    /// Deployment vendor, e.g. `deepseek` or `compatible`.
    pub provider: Provider,
    /// Exact identifier in the deployment profile.
    pub model: String,
    /// Uncached input rate.
    pub input: u64,
    /// Output rate, including reasoning already reported as output.
    pub output: u64,
    /// Discounted cached input. When omitted all input uses the input rate.
    pub cached_input: Option<u64>,
}

fn micros(amount: u128) -> Option<u64> {
    amount.div_ceil(1_000_000).try_into().ok()
}

impl Rate {
    /// Return a per-call estimate rounded up to a microdollar. An absent or
    /// inconsistent breakdown and arithmetic overflow return `None`.
    pub fn estimate(&self, usage: Usage) -> Option<u64> {
        let cached = usage.cached_input.unwrap_or(0);
        let fresh = usage.input?.checked_sub(cached)?;
        let gross = u128::from(fresh) * u128::from(self.input)
            + u128::from(cached) * u128::from(self.cached_input.unwrap_or(self.input));
        micros(gross.checked_add(u128::from(usage.output?) * u128::from(self.output))?)
    }
}

impl Policy {
    pub(crate) fn shared(&self) -> bool {
        self.session_token_limit.is_some() || self.session_cost_limit_microusd.is_some()
    }

    pub(crate) fn validate_budget(&self) -> Result<()> {
        ensure!(
            self.session_token_limit != Some(0) && self.session_cost_limit_microusd != Some(0),
            "session limits must be positive"
        );
        ensure!(
            (self.reserve_tokens > 0) == self.shared(),
            "session limits require positive reserve_tokens and vice versa"
        );
        ensure!(
            self.session_token_limit
                .is_none_or(|n| n >= self.reserve_tokens),
            "reserve_tokens exceeds session token budget"
        );
        for (index, rate) in self.rates.iter().enumerate() {
            ensure!(
                !rate.model.trim().is_empty()
                    && !self.rates[..index]
                        .iter()
                        .any(|r| (rate.provider, &rate.model) == (r.provider, &r.model)),
                "duplicate or empty model price"
            );
        }
        Ok(())
    }

    pub(crate) fn quote(&self, profile: Option<&Profile>) -> Result<Quote> {
        let price = profile
            .and_then(|p| {
                self.rates
                    .iter()
                    .find(|r| p.compat.provider == r.provider && p.model == r.model)
            })
            .cloned();
        let limits = Spend {
            tokens: self.session_token_limit,
            cost_microusd: self.session_cost_limit_microusd,
        };
        let hold = Spend {
            tokens: (self.reserve_tokens != 0).then_some(self.reserve_tokens),
            cost_microusd: price
                .as_ref()
                .filter(|_| self.reserve_tokens != 0)
                .and_then(|p| {
                    let high = p
                        .input
                        .max(p.output)
                        .max(p.cached_input.unwrap_or_default());
                    micros(u128::from(self.reserve_tokens) * u128::from(high))
                }),
        };
        if let Some(limit) = limits.cost_microusd {
            ensure!(
                hold.cost_microusd
                    .context("cost limit requires a matching, representable rate")?
                    <= limit,
                "reservation exceeds session cost budget"
            );
        }
        Ok(Quote {
            price,
            limits,
            hold,
        })
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(crate) struct Spend {
    tokens: Option<u64>,
    cost_microusd: Option<u64>,
}

/// Reservation and price frozen before starting an external operation.
#[derive(Clone)]
pub(crate) struct Quote {
    price: Option<Rate>,
    limits: Spend,
    hold: Spend,
}

impl Quote {
    pub(crate) fn cost(&self, usage: Usage) -> Option<u64> {
        self.price.as_ref()?.estimate(usage)
    }

    pub(crate) fn actual(&self, usage: Usage) -> Spend {
        Spend {
            tokens: usage
                .total
                .or_else(|| usage.input?.checked_add(usage.output?)),
            cost_microusd: self.cost(usage),
        }
    }

    // Read only small meter rows. LEFT JOIN makes missing legacy receipts
    // unknown rather than free. Concurrent calls include each other's holds.
    pub(crate) fn check(&self, db: &Connection) -> Result<()> {
        let mut left = self.limits;
        if left.tokens.is_none() && left.cost_microusd.is_none() {
            return Ok(());
        }
        let mut query = db.prepare_cached(
            "SELECT m.body FROM records AS r LEFT JOIN records AS m
             ON m.agent=r.agent AND m.turn=r.turn AND m.slot='meter.'||substr(r.slot,7)
             WHERE r.slot GLOB 'model.*'",
        )?;
        let mut rows = query.query([])?;
        self.hold.deduct(&mut left)?;
        while let Some(row) = rows.next()? {
            let raw: Option<String> = row.get(0)?;
            let spend: Spend = serde_json::from_str(&raw.context("missing prior session meter")?)?;
            spend.deduct(&mut left)?;
        }
        Ok(())
    }

    pub(crate) fn reserve(&self, db: &Connection, step: Step, round: usize) -> Result<()> {
        self.check(db)?;
        db.execute(
            "INSERT INTO records VALUES(?,?,?,'',?)",
            params![
                step.agent,
                step.turn,
                format!("meter.{round}"),
                serde_json::to_string(&self.hold)?
            ],
        )?;
        Ok(())
    }
}

impl Spend {
    fn deduct(self, left: &mut Self) -> Result<()> {
        if let Some(tokens) = &mut left.tokens {
            *tokens = tokens
                .checked_sub(self.tokens.context("unknown session token usage")?)
                .context("session token budget exhausted")?;
        }
        if let Some(cost) = &mut left.cost_microusd {
            *cost = cost
                .checked_sub(self.cost_microusd.context("unknown session cost")?)
                .context("session cost budget exhausted")?;
        }
        Ok(())
    }

    pub(crate) fn settle(self, db: &Connection, step: Step, round: usize) -> Result<()> {
        let rows = db.execute(
            "UPDATE records SET body=? WHERE agent=? AND turn=? AND slot=?",
            params![
                serde_json::to_string(&self)?,
                step.agent,
                step.turn,
                format!("meter.{round}")
            ],
        )?;
        ensure!(rows == 1, "missing session reservation");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Journal;
    use x_model::{Protocol, Reply};

    fn priced() -> Rate {
        Rate {
            provider: Provider::Compatible,
            model: "local".into(),
            input: 1_000_000,
            output: 3_000_000,
            cached_input: Some(500_000),
        }
    }

    #[test]
    fn breakdown_prices_only_disjoint_counts_and_rounds_once() {
        let usage = Usage {
            input: Some(7),
            cached_input: Some(3),
            output: Some(3),
            reasoning: Some(2),
            total: Some(10),
        };
        assert_eq!(priced().estimate(usage), Some(15));
        assert_eq!(
            priced().estimate(Usage {
                input: None,
                ..usage
            }),
            None
        );
        assert_eq!(
            priced().estimate(Usage {
                cached_input: Some(8),
                ..usage
            }),
            None
        );
        assert_eq!(
            Rate {
                input: u64::MAX,
                ..priced()
            }
            .estimate(Usage {
                input: Some(u64::MAX),
                ..usage
            }),
            None
        );
    }

    #[tokio::test]
    async fn parallel_holds_are_atomic_and_replay_never_reserves_again() -> Result<()> {
        let policy = Policy {
            session_token_limit: Some(12),
            reserve_tokens: 8,
            ..Default::default()
        };
        let db = Journal::memory()?;
        let quote = policy.quote(None)?;
        let a = Step { agent: 2, turn: 0 };
        let b = Step { agent: 3, turn: 0 };
        db.model_once(a, 0, "a".into(), quote.clone(), async {
            let collision = db
                .model_once(b, 0, "b".into(), quote.clone(), async {
                    panic!("overbooked")
                })
                .await;
            assert!(collision.is_err());
            let mut reply = Reply::text(Protocol::Chat, "done".into());
            reply.usage = serde_json::json!({"total_tokens":4});
            Ok(reply)
        })
        .await?;
        db.model_once(b, 0, "b".into(), quote.clone(), async {
            let mut reply = Reply::text(Protocol::Chat, "done".into());
            reply.usage = serde_json::json!({"total_tokens":8});
            Ok(reply)
        })
        .await?;
        assert!(db.check_budget(quote.clone()).await.is_err());
        db.model_once(a, 0, "a".into(), quote, async { panic!("replayed") })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn missing_usage_fails_closed_on_the_next_admission() -> Result<()> {
        let policy = Policy {
            session_token_limit: Some(100),
            reserve_tokens: 1,
            ..Default::default()
        };
        let db = Journal::memory()?;
        let quote = policy.quote(None)?;
        db.model_once(
            Step { agent: 1, turn: 0 },
            0,
            "a".into(),
            quote.clone(),
            async { Ok(Reply::text(Protocol::Chat, "empty".into())) },
        )
        .await?;
        assert!(
            db.check_budget(quote)
                .await
                .unwrap_err()
                .to_string()
                .contains("unknown session token")
        );
        Ok(())
    }
}
