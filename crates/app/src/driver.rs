use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use x_agent::{Action, Agent, Child, Driver};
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
    pub max_depth: u32,
}

#[async_trait]
impl Driver for ModelDriver {
    async fn step(&self, agent: Agent) -> Result<Action> {
        let mut tools: Vec<_> = self
            .tools
            .list()
            .into_iter()
            .map(|s| Tool {
                name: s.name,
                description: s.description,
                schema: s.schema,
            })
            .collect();
        let allow_fork = self.delegate && agent.depth < self.max_depth;
        ensure!(
            !tools.iter().any(|t| t.name == "delegate"),
            "reserved tool name"
        );
        if allow_fork {
            tools.push(Tool {
                name: "delegate".into(),
                description:
                    "Assign independent tasks to children and wait for results. Use alone.".into(),
                schema: json!({
                    "type":"object",
                    "properties":{"tasks":{"type":"array","items":{"type":"string"}}},
                    "required":["tasks"], "additionalProperties":false
                }),
            });
        }
        let mut request = Request {
            instructions: self.instructions.clone(),
            prompt: json!({"task":agent.task,"history":agent.history,"inbox":agent.inbox})
                .to_string(),
            options: self.options.clone(),
            tools,
            ..Default::default()
        };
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
                if call.name == "delegate" {
                    ensure!(
                        allow_fork && reply.calls.len() == 1,
                        "unexpected delegation"
                    );
                    let tasks = call.args["tasks"].as_array().context("expected tasks")?;
                    return Ok(Action::Fork(
                        tasks
                            .iter()
                            .map(|v| {
                                let task = v
                                    .as_str()
                                    .filter(|s| !s.trim().is_empty())
                                    .context("empty task")?;
                                Ok(Child {
                                    task: task.into(),
                                    inherit: false,
                                })
                            })
                            .collect::<Result<Vec<_>>>()?,
                    ));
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
