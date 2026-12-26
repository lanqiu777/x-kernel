use crate::{RoleConfig, team};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::json;
use std::collections::BTreeMap;
use std::{sync::Arc, time::Duration};
use x_agent::{Action, Agent, Driver};
use x_kernel::Event;
use x_model::{Model, Options, Request, Tool, Turn};
use x_tools::Registry;

pub struct StreamEvent {
    pub agent: x_agent::Id,
    pub round: usize,
    pub update: x_model::Update,
}

pub struct ModelDriver {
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
            .list()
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
                .any(|t| team::RESERVED.contains(&t.name.as_str())),
            "reserved team tool name"
        );
        tools.extend(team::tools(self, agent)?);
        let mut instructions = self.instructions.clone();
        if let Some(role) = role {
            instructions.push('\n');
            instructions.push_str(&role.instructions);
        }
        Ok(Request {
            instructions,
            prompt: json!({"id":agent.id,"parent":agent.parent,"role":agent.role,
                "task":agent.task,"history":agent.history,"inbox":agent.inbox})
            .to_string(),
            options: self.options.clone(),
            tools,
            ..Default::default()
        })
    }
}

#[async_trait]
impl Driver for ModelDriver {
    async fn step(&self, agent: Agent) -> Result<Action> {
        let mut request = self.prepare(&agent)?;
        let model = if agent.depth == 0 {
            &self.model
        } else {
            self.worker.as_ref().unwrap_or(&self.model)
        };
        for round in 0..self.max_calls {
            let reply = model
                .generate(&request, &mut |update| {
                    self.stream.emit(&StreamEvent {
                        agent: agent.id,
                        round,
                        update,
                    })
                })
                .await?;
            if reply.calls.is_empty() {
                return Ok(Action::Finish(reply.text));
            }
            ensure!(reply.calls.len() <= 16, "too many tools in one response");
            for call in &reply.calls {
                ensure!(
                    request.tools.iter().any(|t| t.name == call.name),
                    "undeclared tool {}",
                    call.name
                );
                if let Some(action) = team::parse(self, &agent, call)? {
                    ensure!(reply.calls.len() == 1, "team actions must be issued alone");
                    return Ok(action);
                }
            }
            ensure!(round + 1 < self.max_calls, "model round limit reached");
            let mut outputs = vec![];
            for call in &reply.calls {
                let output = self
                    .tools
                    .invoke(&call.name, call.args.clone(), Duration::from_secs(30))
                    .await?;
                outputs.push(output);
            }
            request.turns.push(Turn::new(reply, outputs)?);
        }
        anyhow::bail!("model round limit reached")
    }
}
