//! Offline validation. No secrets are read and no subprocesses are started.
use crate::Config;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use x_model::{Request, Tool};

impl Config {
    /// Declared root grants, prior to provider negotiation and plugin discovery.
    /// The model trace records the effective schemas for a particular call.
    pub fn root_tool_names(&self) -> Vec<String> {
        let mut names = self.allow.clone();
        if !self.available_skills.is_empty() {
            names.push(crate::library::READ.to_owned());
        }
        let delegate = self.delegate && self.limits.depth > 0;
        for &name in crate::team::RESERVED {
            let enabled = match name {
                "delegate" => delegate,
                "spawn" => delegate && self.team,
                _ => self.team,
            };
            if enabled {
                names.push(name.into());
            }
        }
        names
    }

    /// Validate role and model capabilities without mounting external services.
    pub fn plan(&self) -> Result<Value> {
        self.policy.validate()?;
        self.limits.validate()?;
        ensure!(
            (1..=64).contains(&self.max_calls),
            "max_calls outside 1..64"
        );
        ensure!(
            self.roles.keys().all(|name| x_agent::valid_role(name)),
            "invalid or reserved worker role"
        );
        ensure!(
            self.skill_root.is_some()
                || (self.available_skills.is_empty() && self.skills.is_empty()),
            "missing skill_root"
        );
        let mut rows = Vec::new();
        let workers = std::iter::once("worker").chain(
            self.roles
                .keys()
                .map(String::as_str)
                .filter(|name| *name != "worker"),
        );
        for name in std::iter::once("root").chain(workers) {
            let root = name == "root";
            let role = self.roles.get(name);
            let profile = if root {
                &self.model
            } else {
                self.worker.as_ref().unwrap_or(&self.model)
            };
            let options = role
                .and_then(|r| r.options.as_ref())
                .unwrap_or(&self.options);
            self.policy.quote(Some(profile))?;
            ensure!(
                self.policy.summary_bytes == 0 || !profile.continuation,
                "local compression requires client-managed history"
            );
            ensure!(
                !self.policy.shared() || options.retries == 0,
                "shared budget requires retries disabled"
            );
            let allow = role.map_or(&self.allow, |r| &r.allow);
            let skills = role.map_or(&self.available_skills, |r| &r.skills);
            ensure!(
                allow.iter().all(|tool| self.allow.contains(tool)),
                "{name} requests a tool outside the allowlist"
            );
            ensure!(
                skills.iter().all(|s| self.available_skills.contains(s)),
                "{name} requests unavailable skill"
            );
            let delegate = self.delegate
                && role.is_none_or(|r| r.delegate)
                && self.limits.depth > u32::from(!root);
            let team = self.team && role.is_none_or(|r| r.team);
            let tools = team || delegate || !allow.is_empty() || !skills.is_empty();
            // Presence matters for capability conflicts. Actual tool schemas
            // are discovered and validated when mounting the trusted plugin.
            let probe = Tool {
                name: "probe".into(),
                description: String::new(),
                schema: json!({"type":"object"}),
            };
            let request = Request {
                options: options.clone(),
                tools: tools.then_some(probe).into_iter().collect(),
                ..Default::default()
            };
            let plan = profile
                .negotiate(&request)
                .with_context(|| format!("incompatible options for {name}"))?;
            rows.push(json!({"role":name,"protocol":profile.protocol,"model":profile.model,"stream":options.stream,
                "search":options.search,"max_tokens":plan.max_tokens,"tools":tools,"delegate":delegate,"team":team}));
        }
        Ok(Value::Array(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_worker_can_use_a_text_only_model() -> Result<()> {
        let mut cfg: Config = serde_json::from_value(json!({
            "model":{"provider":"openai","endpoint":"https://example.com","model":"a"},
            "worker":{"protocol":"chat","endpoint":"https://example.org","model":"b"},
            "team":true,"delegate":true,"options":{"stream":true},
            "roles":{"worker":{"options":{"stream":false}}}
        }))?;
        let plan = cfg.plan()?;
        assert_eq!(plan[1]["tools"], false);
        assert_eq!(plan[1]["stream"], false);
        cfg.roles.get_mut("worker").unwrap().team = true;
        assert!(cfg.plan().is_err());
        Ok(())
    }
}
