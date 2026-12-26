//! Typed team control surface. Every operation crosses a scheduler boundary,
//! and is intentionally disjoint from the ordinary tools registry.
use crate::{ModelDriver, RoleConfig};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use x_agent::{Action, Agent, Assignment, Child, Id};
use x_model::{Call, Tool};

pub(crate) const RESERVED: &[&str] = &[
    "delegate",
    "spawn",
    "send_message",
    "list_agents",
    "inspect_agent",
    "wait",
    "join",
    "cancel_agent",
];

pub(crate) fn role_config<'a>(
    driver: &'a ModelDriver,
    agent: &Agent,
) -> Result<Option<&'a RoleConfig>> {
    if agent.parent.is_none() {
        return Ok(None);
    }
    let role = driver.roles.get(&agent.role);
    ensure!(
        role.is_some() || agent.role == "worker",
        "unknown worker role {}",
        agent.role
    );
    Ok(role)
}

fn spec(name: &str, description: &str, properties: Value, required: &[&str]) -> Tool {
    Tool {
        name: name.into(),
        description: format!("{description} Issue as the only tool call in a turn."),
        schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
    }
}

pub(crate) fn tools(driver: &ModelDriver, agent: &Agent) -> Result<Vec<Tool>> {
    let role = role_config(driver, agent)?;
    let team = driver.team && role.is_none_or(|r| r.team);
    let delegate =
        driver.delegate && role.is_none_or(|r| r.delegate) && agent.depth < driver.max_depth;
    let mut tools = Vec::new();
    if delegate {
        tools.push(spec(
            "delegate",
            "Assign independent tasks and automatically wait for children.",
            json!({"tasks":{"type":"array","items":{"type":"string"}}}),
            &["tasks"],
        ));
    }
    if !team {
        return Ok(tools);
    }
    if delegate {
        let mut roles = vec![];
        if agent.parent.is_none() {
            roles.push("worker");
            roles.extend(
                driver
                    .roles
                    .keys()
                    .map(String::as_str)
                    .filter(|s| *s != "worker"),
            );
        } else {
            roles.push(agent.role.as_str());
        }
        tools.push(spec("spawn","Start children without waiting. The next inbox contains ids in task order.",
            json!({"tasks":{"type":"array","items":{
                "type":"object","properties":{"task":{"type":"string"},"role":{"type":"string","enum":roles}},
                "required":["task","role"],"additionalProperties":false
            }}}), &["tasks"]));
    }
    let id = json!({"id":{"type":"integer"}});
    tools.extend([
        spec(
            "list_agents",
            "List visible agents with id, role and status.",
            json!({}),
            &[],
        ),
        spec(
            "inspect_agent",
            "Read status only, without task or transcript.",
            id.clone(),
            &["id"],
        ),
        spec(
            "send_message",
            "Send text to a parent, direct child or sibling. A receipt arrives in the next inbox.",
            json!({"id":{"type":"integer"},"text":{"type":"string"}}),
            &["id", "text"],
        ),
        spec(
            "wait",
            "Suspend until a new message or child result arrives.",
            json!({}),
            &[],
        ),
        spec(
            "join",
            "Wait for all direct children, unless interrupted by a message.",
            json!({}),
            &[],
        ),
        spec(
            "cancel_agent",
            "Cancel a direct child and its descendants.",
            id,
            &["id"],
        ),
    ]);
    Ok(tools)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tasks<T> {
    tasks: Vec<T>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    id: Id,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessage {
    id: Id,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

/// Decode only advertised control names. Reject unknown fields instead of
/// silently ignoring caller-provided ids, permissions or context overrides.
pub(crate) fn parse(driver: &ModelDriver, agent: &Agent, call: &Call) -> Result<Option<Action>> {
    let name = call.name.as_str();
    if !RESERVED.contains(&name) {
        return Ok(None);
    }
    ensure!(
        tools(driver, agent)?.iter().any(|t| t.name == name),
        "team operation denied"
    );
    let args = call.args.clone();
    let action = match name {
        "delegate" => {
            let tasks: Tasks<String> = serde_json::from_value(args)?;
            ensure!(!tasks.tasks.is_empty(), "expected at least one task");
            Action::Fork(
                tasks
                    .tasks
                    .into_iter()
                    .map(|task| Child {
                        task,
                        inherit: false,
                    })
                    .collect(),
            )
        }
        "spawn" => {
            let tasks: Tasks<Assignment> = serde_json::from_value(args)?;
            ensure!(!tasks.tasks.is_empty(), "expected at least one task");
            for t in &tasks.tasks {
                ensure!(
                    t.role == "worker" || driver.roles.contains_key(&t.role),
                    "undeclared role"
                );
                ensure!(
                    agent.parent.is_none() || agent.role == t.role,
                    "worker cannot change roles"
                );
            }
            Action::Spawn(tasks.tasks)
        }
        "send_message" => {
            let SendMessage { id, text } = serde_json::from_value(args)?;
            Action::Send(id, text)
        }
        "inspect_agent" => Action::Inspect(serde_json::from_value::<Target>(args)?.id),
        "cancel_agent" => Action::Cancel(serde_json::from_value::<Target>(args)?.id),
        _ => {
            let _: NoArgs = serde_json::from_value(args).context("expected no arguments")?;
            match name {
                "wait" => Action::Wait,
                "join" => Action::Join,
                "list_agents" => Action::List,
                _ => anyhow::bail!("unknown team operation"),
            }
        }
    };
    Ok(Some(action))
}

#[cfg(test)]
mod tests;
