//! Assemble a role-scoped request, dispatch journaled effects and translate
//! a model response into exactly one scheduler action.
mod dispatch;
use crate::{
    DriverHooks, Invocation, Journal, Library, Operation, Policy, RoleConfig,
    journal::{Site, Step},
    library,
    session::Accounting,
    team,
};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use x_agent::{Action, Agent, Driver};
use x_kernel::Event;
use x_model::{Exchange, Model, Options, Request, Tool, Turn};
use x_tools::Registry;

/// Live update from a single logical generation. Coordinates match the model
/// trace and tool timeline. Only committed history is safe to use for replay.
pub struct StreamEvent {
    pub turn: u64,
    pub agent: x_agent::Id,
    pub round: usize,
    pub update: x_model::Update,
}

/// Converts one scheduler step into a bounded sequence of generations and tools.
/// A child inherits the worker deployment and receives only its role grants.
/// Host policy and hooks run before an external effect is claimed in SQLite.
pub struct ModelDriver {
    pub hooks: Arc<DriverHooks>,
    pub journal: Option<Journal>,
    pub profile_key: String,
    pub library: Library,
    pub policy: Policy,
    pub model: Arc<dyn Model>,
    pub worker: Option<Arc<dyn Model>>,
    pub stream: Arc<Event<StreamEvent>>,
    pub tools: Arc<Registry>,
    pub instructions: String,
    pub options: Options,
    pub max_calls: usize,
    pub delegate: bool,
    pub team: bool,
    pub roles: Arc<BTreeMap<String, RoleConfig>>,
    pub max_depth: u32,
}

impl ModelDriver {
    pub(crate) fn prepare(&self, agent: &Agent) -> Result<Request> {
        let role = team::role_config(self, agent)?;
        let mut tools: Vec<_> = self
            .tools
            .list_for(agent.parent.is_none())
            .into_iter()
            .filter(|s| role.is_none_or(|r| r.allow.contains(&s.name)))
            .map(|s| Tool {
                name: s.name,
                description: s.description,
                schema: s.schema,
            })
            .collect();
        ensure!(
            !tools
                .iter()
                .any(|t| t.name == library::READ || team::RESERVED.contains(&t.name.as_str())),
            "reserved team tool name"
        );
        tools.extend(team::tools(self, agent)?);
        let mut instructions = self.instructions.clone();
        if let Some(role) = role {
            instructions.push('\n');
            instructions.push_str(&role.instructions);
        }
        self.add_skills(agent, &mut tools, &mut instructions)?;
        Ok(Request {
            instructions,
            prompt: json!({"id":agent.id,"parent":agent.parent,"role":agent.role,
                "task":agent.task,"history":if agent.memory.is_null(){&agent.history[..]}else{&[][..]},"inbox":agent.inbox})
            .to_string(),
            options: role.and_then(|r| r.options.clone()).unwrap_or_else(||self.options.clone()),
            tools,
            ..Default::default()
        })
    }
}

#[async_trait]
impl Driver for ModelDriver {
    async fn step(&self, agent: Agent) -> Result<Action> {
        match &self.journal {
            Some(db) => self.execute(agent, db).await,
            None => self.execute(agent, &Journal::memory()?).await,
        }
    }
    async fn step_scoped(&self, agent: Agent, owner: &x_kernel::Scope) -> Result<Action> {
        if let Some(db) = &self.journal {
            return self.execute(agent, db).await;
        }
        // Ephemeral mounts can serve several independent teams, all with
        // identical numeric ids. Never cache these journals on the driver.
        if owner.service::<Journal>().is_err() {
            owner.provide(Journal::memory()?)?;
        }
        let db = owner.service::<Journal>()?;
        self.execute(agent, &db).await
    }
}

impl ModelDriver {
    async fn execute(&self, agent: Agent, db: &Journal) -> Result<Action> {
        let step = Step {
            agent: agent.id,
            turn: agent.turns,
        };
        let mut req = self.prepare(&agent)?;
        let original_prompt = req.prompt.clone();
        let mut accounting: Accounting = if agent.memory.is_null() {
            Accounting::default()
        } else {
            serde_json::from_value(agent.memory.clone())?
        };
        let model = if agent.depth == 0 {
            &self.model
        } else {
            self.worker.as_ref().unwrap_or(&self.model)
        };
        let quote = self.policy.quote(model.deployment())?;
        for round in 0..self.max_calls {
            accounting.check(&self.policy)?;
            req.prompt.clone_from(&original_prompt);
            let context = db
                .render_context(step, &self.policy, model.deployment(), &mut req)
                .await?;
            let key = self.policy.prepare(&self.profile_key, &mut req)?;
            let invocation = |operation| Invocation {
                agent: agent.id,
                role: agent.role.clone(),
                turn: agent.turns,
                round,
                operation,
            };
            let model_call = invocation(Operation::Model);
            self.hooks.before.check(&model_call)?;
            let mut fresh = false;
            let reply = db
                .model_once(step, round, key, quote.clone(), async {
                    fresh = true;
                    self.generate(db, step, round, model.as_ref(), &req, context)
                        .await
                })
                .await?;
            let usage = reply.tokens();
            self.hooks.usage.emit(&(model_call, usage));
            accounting.record(usage);
            if reply.calls.is_empty() {
                let action = Action::Finish(reply.text.clone());
                db.remember(
                    step,
                    Exchange::new(original_prompt, req.turns, reply)?,
                    None,
                )
                .await?;
                return Ok(Action::Record(
                    serde_json::to_value(accounting)?,
                    Box::new(action),
                ));
            }
            ensure!(reply.calls.len() <= 16, "too many tools in one response");
            for call in &reply.calls {
                ensure!(
                    req.tools.iter().any(|t| t.name == call.name),
                    "undeclared tool {}",
                    call.name
                );
                if let Some(action) = team::parse(self, &agent, call)? {
                    ensure!(reply.calls.len() == 1, "team actions must be issued alone");
                    self.hooks
                        .before
                        .check(&invocation(Operation::Team(call.name.clone())))?;
                    let span =
                        fresh.then(|| db.run().tool(step.agent, step.turn, round, &call.name));
                    let team = (round, call.name.clone());
                    req.turns
                        .push(Turn::new(reply, vec![json!({"submitted":true})])?);
                    db.remember(
                        step,
                        Exchange::tools(original_prompt, req.turns)?,
                        Some(team),
                    )
                    .await?;
                    if let Some(span) = span {
                        span.finish(true, None, None);
                    }
                    return Ok(Action::Record(
                        serde_json::to_value(accounting)?,
                        Box::new(action),
                    ));
                }
            }
            ensure!(round + 1 < self.max_calls, "model round limit reached");
            accounting.check(&self.policy)?;
            let mut outputs = vec![];
            for (i, call) in reply.calls.iter().enumerate() {
                let operation = if call.name == library::READ {
                    Operation::Skill
                } else {
                    Operation::Tool(call.name.clone())
                };
                self.hooks.before.check(&invocation(operation))?;
                let value = db
                    .tool_once(
                        step,
                        Site::Tool {
                            round,
                            index: i,
                            name: call.name.clone(),
                        },
                        serde_json::to_string(call)?,
                        self.policy.shared().then(|| quote.clone()),
                        async {
                            let span = db.run().tool(step.agent, step.turn, round, &call.name);
                            let raw = if call.name == library::READ {
                                self.read_skill(&agent, call).await
                            } else {
                                self.tools
                                    .invoke(
                                        &call.name,
                                        call.args.clone(),
                                        self.tools.invocation_timeout(&call.name),
                                    )
                                    .await
                            }
                            .and_then(|raw| self.policy.bound(raw));
                            span.finish(raw.is_ok(), None, None);
                            raw
                        },
                    )
                    .await?;
                outputs.push(value);
            }
            req.turns.push(Turn::new(reply, outputs)?);
        }
        anyhow::bail!("model round limit reached")
    }
}
