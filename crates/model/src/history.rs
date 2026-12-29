//! An exchange is the atomic unit of truncation. Never split calls from results.
use crate::{Profile, Protocol, Reply, Request, Turn};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;

/// Smallest replayable unit. Keep its prompt, tool rounds and optional terminal answer together.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exchange {
    prompt: String,
    turns: Vec<Turn>,
    reply: Option<Reply>,
}

impl Exchange {
    /// Validate a completed exchange. Reject unresolved tool calls in the terminal reply.
    pub fn new(prompt: String, turns: Vec<Turn>, reply: Reply) -> Result<Self> {
        let ex = Self {
            prompt,
            turns,
            reply: Some(reply),
        };
        ex.validate()?;
        Ok(ex)
    }

    /// End at a tool boundary, for example before handing control to children.
    pub fn tools(prompt: String, turns: Vec<Turn>) -> Result<Self> {
        let ex = Self {
            prompt,
            turns,
            reply: None,
        };
        ex.validate()?;
        Ok(ex)
    }

    /// Original user message that began this exchange.
    pub fn prompt(&self) -> &str {
        &self.prompt
    }
    /// Settled tool rounds in execution order.
    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }
    /// Terminal answer, absent at a handoff boundary.
    pub fn reply(&self) -> Option<&Reply> {
        self.reply.as_ref()
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.reply.is_some() || !self.turns.is_empty(),
            "exchange has no assistant response"
        );
        if let Some(reply) = &self.reply {
            ensure!(
                reply.calls.is_empty(),
                "terminal response has unresolved calls"
            );
        }
        for turn in &self.turns {
            ensure!(
                !turn.reply.calls.is_empty() && turn.reply.calls.len() == turn.results.len(),
                "incomplete tool round"
            );
        }
        Ok(())
    }
}

// Native history and tool arguments can contain sensitive user data.
impl fmt::Debug for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Exchange")
            .field("rounds", &self.turns.len())
            .field("terminal", &self.reply.is_some())
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reply")
            .field("protocol", &self.protocol)
            .field("tool_count", &self.calls.len())
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Turn")
            .field("reply", &self.reply)
            .finish_non_exhaustive()
    }
}

impl Profile {
    /// Bind a trusted custom transport's response before saving an exchange.
    /// HTTP clients perform this automatically. Never rebind a foreign record.
    pub fn bind(&self, mut reply: Reply) -> Result<Reply> {
        self.validate_endpoint()?;
        self.check_origin(&reply, false)?;
        reply.origin = Some((self.endpoint.clone(), self.model.clone()));
        Ok(reply)
    }

    fn check_origin(&self, reply: &Reply, durable: bool) -> Result<()> {
        ensure!(
            reply.protocol == self.protocol,
            "cannot replay across protocols"
        );
        match &reply.origin {
            Some((endpoint, model)) => ensure!(
                endpoint == &self.endpoint && model == &self.model,
                "replay belongs to a different endpoint or model"
            ),
            None => ensure!(!durable, "missing origin for persisted exchange"),
        }
        Ok(())
    }

    pub(crate) fn validate_history(&self, r: &Request) -> Result<()> {
        for e in &r.history {
            e.validate()?;
            for reply in e.turns.iter().map(|t| &t.reply).chain(e.reply.iter()) {
                self.check_origin(reply, true)?;
            }
        }
        for t in &r.turns {
            self.check_origin(&t.reply, false)?;
            ensure!(
                !t.reply.calls.is_empty() && t.reply.calls.len() == t.results.len(),
                "invalid tool round"
            );
        }
        Ok(())
    }

    fn user(&self, prompt: &str) -> Value {
        if self.protocol == Protocol::Gemini {
            json!({"role":"user","parts":[{"text":prompt}]})
        } else {
            json!({"role":"user","content":prompt})
        }
    }

    fn assistant(&self, reply: &Reply, history: &mut Vec<Value>) {
        if !reply.native.is_empty() {
            history.extend(reply.native.iter().cloned());
        } else if self.protocol == Protocol::Gemini {
            history.push(json!({"role":"model","parts":[{"text":reply.text}]}));
        } else {
            history.push(json!({"role":"assistant","content":reply.text}));
        }
    }

    pub(crate) fn replay(
        &self,
        r: &Request,
        body: &mut Value,
        history: &mut Vec<Value>,
    ) -> Result<()> {
        // Server-managed continuations transmit only the new tail. If the last
        // exchange ended at a tool boundary its results have not yet been sent.
        if self.continuation {
            let last = r.turns.last().map(|t| (&t.reply, Some(t))).or_else(|| {
                let e = r.history.last()?;
                e.reply
                    .as_ref()
                    .map(|reply| (reply, None))
                    .or_else(|| e.turns.last().map(|t| (&t.reply, Some(t))))
            });
            if let Some((reply, round)) = last {
                body["previous_response_id"] = json!(
                    reply
                        .response_id
                        .as_deref()
                        .filter(|id| !id.is_empty())
                        .context("missing response id")?
                );
                if let Some(turn) = round {
                    self.results(turn, history)?;
                }
                if !r.turns.is_empty() {
                    return Ok(());
                }
            }
        } else {
            for e in &r.history {
                history.push(self.user(&e.prompt));
                for t in &e.turns {
                    self.assistant(&t.reply, history);
                    self.results(t, history)?;
                }
                if let Some(reply) = e.reply() {
                    self.assistant(reply, history);
                }
            }
        }
        history.push(self.user(&r.prompt));
        for t in &r.turns {
            self.assistant(&t.reply, history);
            self.results(t, history)?;
        }
        Ok(())
    }
}
