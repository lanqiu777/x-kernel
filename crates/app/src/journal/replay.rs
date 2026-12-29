//! Claim before dispatch, settle once, and reconstruct only complete exchanges.
mod context;
use super::{Journal, Site, Step, timeline};
use crate::budget::{Quote, Spend};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use x_model::{Exchange, Reply};

impl Journal {
    // An interrupted external call has an unknown outcome. It must never
    // automatically be repeated, even if the reissued plan looks identical.
    #[cfg(test)]
    pub(super) async fn claim(
        &self,
        s: Step,
        site: Site,
        identity: String,
    ) -> Result<Option<String>> {
        self.claim_with(s, site, identity, None).await
    }

    async fn claim_with(
        &self,
        s: Step,
        site: Site,
        identity: String,
        quote: Option<Quote>,
    ) -> Result<Option<String>> {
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
            if let Some(quote) = quote {
                match &site {
                    Site::Model(round) => quote.reserve(&tx, s, *round)?,
                    Site::Tool { .. } => quote.check(&tx)?,
                }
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

    async fn finish(&self, s: Step, site: Site, body: String, spend: Option<Spend>) -> Result<()> {
        let slot = site.slot();
        self.with(move |db| {
            let tx = db.transaction()?;
            let rows = tx.execute(
                "UPDATE records SET body=? WHERE agent=? AND turn=? AND slot=? AND body IS NULL",
                params![body, s.agent, s.turn, slot],
            )?;
            ensure!(rows == 1, "unexpected settlement");
            if let (Site::Model(round), Some(spend)) = (&site, spend) {
                spend.settle(&tx, s, *round)?;
            }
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

    pub(crate) async fn check_budget(&self, quote: Quote) -> Result<()> {
        self.with(move |db| quote.check(db)).await
    }

    // Recovery consumes the existing receipt before consulting today's
    // remaining budget. A completed request is never charged twice.
    pub(crate) async fn model_once(
        &self,
        s: Step,
        round: usize,
        identity: String,
        quote: Quote,
        work: impl Future<Output = Result<Reply>>,
    ) -> Result<Reply> {
        let site = Site::Model(round);
        if let Some(saved) = self
            .claim_with(s, site.clone(), identity, Some(quote.clone()))
            .await?
        {
            return Ok(serde_json::from_str(&saved)?);
        }
        let result = work.await?;
        self.finish(
            s,
            site,
            serde_json::to_string(&result)?,
            Some(quote.actual(result.tokens())),
        )
        .await?;
        Ok(result)
    }

    #[cfg(test)]
    pub(crate) async fn once<T, F>(
        &self,
        s: Step,
        site: Site,
        identity: String,
        work: F,
    ) -> Result<T>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
        F: Future<Output = Result<T>>,
    {
        self.tool_once(s, site, identity, None, work).await
    }

    pub(crate) async fn tool_once<T, F>(
        &self,
        s: Step,
        site: Site,
        identity: String,
        quote: Option<Quote>,
        work: F,
    ) -> Result<T>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
        F: std::future::Future<Output = Result<T>>,
    {
        if let Some(saved) = self.claim_with(s, site.clone(), identity, quote).await? {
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
        self.finish(s, site, serde_json::to_string(&result)?, None)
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
    pub(crate) async fn history(
        &self,
        step: Step,
        limit: usize,
        require_latest: bool,
    ) -> Result<Vec<Exchange>> {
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
                if raw.len() > budget && (!require_latest || !out.is_empty()) {
                    break;
                }
                budget = budget.saturating_sub(raw.len());
                out.push(serde_json::from_str(&raw)?);
            }
            out.reverse();
            Ok(out)
        })
        .await
    }
}
