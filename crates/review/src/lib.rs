//! Deterministic triage of existing reports. No repository or network access.
#![deny(missing_docs)]
#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A finding as supplied by a producer of flat JSON reports.
#[derive(Debug, Deserialize)]
pub struct Observation {
    /// Producer label retained for attribution.
    pub engine: String,
    /// Rule identifier scoped to the producer.
    pub rule: String,
    /// Opaque location label from the input. Never resolve it on the host.
    pub file: String,
    /// One-based source line. Zero moves an observation to unlocated evidence.
    pub line: u64,
    /// Producer-supplied text. May contain untrusted or confidential data.
    pub message: String,
}
/// Exact label and line used to group independent findings.
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    /// Opaque location label from the input. Never resolve it on the host.
    pub file: String,
    /// One-based source line. Zero moves an observation to unlocated evidence.
    pub line: u64,
}
/// Bounded message excerpt with the origin of the full observation.
#[derive(Serialize)]
pub struct Evidence {
    /// Producer label retained for attribution.
    pub engine: String,
    /// Rule identifier scoped to the producer.
    pub rule: String,
    /// Producer-supplied text. May contain untrusted or confidential data.
    pub message: String,
    /// JSON pointer into the original, unchanged report.
    pub pointer: String,
    /// True when the excerpt dropped at least one Unicode scalar value.
    pub truncated: bool,
}
/// All observations with the same file label and line.
#[derive(Serialize)]
pub struct Group {
    /// Common grouping key.
    pub location: Location,
    /// Individual observations in encounter order, including duplicates.
    pub evidence: Vec<Evidence>,
}
/// Summary of a supplied report. No files referenced by the report are read.
#[derive(Serialize)]
pub struct Report {
    /// Located evidence ordered by file label and line.
    pub groups: Vec<Group>,
    /// Observations without both a file label and a positive line number.
    pub unlocated: Vec<Evidence>,
    /// Nonfatal parsing issues discovered while processing input records.
    pub diagnostics: Vec<String>,
}
/// Keep independent evidence, even when multiple rules refer to one line.
/// Tool locations are opaque labels and must never be opened as local paths.
pub fn summarize(input: &Value, max_chars: usize) -> Result<Report> {
    ensure!(max_chars > 0, "empty excerpt budget");
    let mut groups: BTreeMap<Location, Vec<Evidence>> = BTreeMap::new();
    let mut unlocated = vec![];
    let mut diagnostics = vec![];
    let mut add = |ob: Observation, pointer: String| {
        let mut chars = ob.message.chars();
        let message = chars.by_ref().take(max_chars).collect();
        let evidence = Evidence {
            engine: ob.engine,
            rule: ob.rule,
            message,
            pointer,
            truncated: chars.next().is_some(),
        };
        if ob.file.is_empty() || ob.line == 0 {
            unlocated.push(evidence)
        } else {
            groups
                .entry(Location {
                    file: ob.file,
                    line: ob.line,
                })
                .or_default()
                .push(evidence);
        }
    };
    if let Some(runs) = input["runs"].as_array() {
        for (i, run) in runs.iter().enumerate() {
            let engine = run
                .pointer("/tool/driver/name")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            if let Some(invocations) = run["invocations"].as_array() {
                for invocation in invocations {
                    if invocation["executionSuccessful"] == false {
                        diagnostics.push(format!("run {i}: reported execution failure"));
                    }
                }
            }
            let Some(results) = run["results"].as_array() else {
                diagnostics.push(format!("run {i}: missing results"));
                continue;
            };
            for (j, r) in results.iter().enumerate() {
                let physical = &r["locations"][0]["physicalLocation"];
                add(
                    Observation {
                        engine: engine.into(),
                        rule: r["ruleId"].as_str().unwrap_or("unknown").into(),
                        file: physical["artifactLocation"]["uri"]
                            .as_str()
                            .unwrap_or_default()
                            .into(),
                        line: physical["region"]["startLine"].as_u64().unwrap_or_default(),
                        message: r["message"]["text"]
                            .as_str()
                            .or_else(|| r["message"]["markdown"].as_str())
                            .unwrap_or_default()
                            .into(),
                    },
                    format!("/runs/{i}/results/{j}"),
                );
            }
        }
    } else {
        let rows = input
            .as_array()
            .context("expected SARIF runs or a JSON array of observations")?;
        for (i, row) in rows.iter().enumerate() {
            add(
                serde_json::from_value(row.clone()).with_context(|| format!("record {i}"))?,
                format!("/{i}"),
            );
        }
    }
    Ok(Report {
        groups: groups
            .into_iter()
            .map(|(location, evidence)| Group { location, evidence })
            .collect(),
        unlocated,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn origins_survive_grouping() -> Result<()> {
        let v = json!([{"engine":"a","rule":"1","file":"foo","line":1,"message":"中文示例"},
            {"engine":"b","rule":"2","file":"foo","line":1,"message":"test"}]);
        let out = summarize(&v, 2)?;
        assert_eq!(out.groups.len(), 1);
        let e = &out.groups[0].evidence;
        assert_eq!(e[0].message, "中文");
        assert!(e[0].truncated);
        assert_eq!(v.pointer(&e[1].pointer).unwrap()["engine"], "b");
        Ok(())
    }
    #[test]
    fn keep_unknown_locations_and_failed_runs() -> Result<()> {
        let report = summarize(
            &json!({"runs":[{"invocations":[{"executionSuccessful":false}],"results":[{"ruleId":"example"}]}]}),
            80,
        )?;
        assert_eq!(report.unlocated.len(), 1);
        assert_eq!(report.diagnostics.len(), 1);
        Ok(())
    }
}
