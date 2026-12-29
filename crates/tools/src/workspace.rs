//! A trusted host selects exact files at installation. Model-facing requests
//! resolve aliases against an immutable in-memory snapshot and never open paths.
mod root;
use crate::{Registry, Spec, Tool};
use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
pub use root::WorkspaceRoot;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use tokio::{fs, io::AsyncReadExt};
use x_kernel::{Context, Manifest, Plugin};

const MAX_FILES: usize = 32;
const MAX_FILE: usize = 1024 * 1024;
const MAX_TOTAL: usize = 4 * MAX_FILE;
const MAX_LINES: usize = 200;
const MAX_RESULTS: usize = 64;
const MAX_OUTPUT: usize = 32 * 1024;

/// Host-defined mapping used to build a read-only text snapshot.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// Up to 32 trusted paths keyed by model-visible aliases.
    pub files: BTreeMap<String, PathBuf>,
}

struct Document {
    text: String,
    lines: usize,
}

type Documents = BTreeMap<String, Document>;

/// Installation consumes only these validated documents. No file is reopened.
pub struct WorkspaceSnapshot(Arc<Documents>);

impl Workspace {
    /// Resolve the allowlist once, before committing a new session to disk.
    /// With a root, paths must be relative to that directory.
    pub async fn snapshot(&self, root: Option<&WorkspaceRoot>) -> Result<WorkspaceSnapshot> {
        ensure!(
            (1..=MAX_FILES).contains(&self.files.len()),
            "workspace must contain 1..32 files"
        );
        let mut remaining = MAX_TOTAL;
        let mut docs = Documents::new();
        for (alias, path) in &self.files {
            ensure!(
                (1..=64).contains(&alias.len())
                    && !matches!(alias.as_str(), "." | "..")
                    && alias
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
                "invalid workspace alias"
            );
            let limit = remaining.min(MAX_FILE);
            let file = async {
                if let Some(root) = root {
                    return root.file(path).await;
                }
                // Trusted, explicit host paths retain the original behaviour.
                let metadata = fs::symlink_metadata(path).await?;
                ensure!(metadata.is_file(), "expected regular file for {alias}");
                Ok(fs::File::open(path).await?)
            }
            .await
            .with_context(|| {
                let full = root.map_or_else(|| path.clone(), |root| root.path().join(path));
                format!(
                    "cannot open workspace file {alias} at {} (expected regular file)",
                    full.display()
                )
            })?;
            let metadata = file.metadata().await?;
            ensure!(metadata.is_file(), "expected regular file for {alias}");
            ensure!(
                metadata.len() <= limit as u64,
                "workspace limit exceeded by {alias}"
            );
            let mut bytes = Vec::new();
            file.take(limit as u64 + 1).read_to_end(&mut bytes).await?;
            ensure!(bytes.len() <= limit, "workspace limit exceeded by {alias}");
            ensure!(!bytes.contains(&0), "binary file {alias}");
            remaining -= bytes.len();
            let text = String::from_utf8(bytes)
                .map_err(|_| anyhow::anyhow!("invalid UTF-8 in {alias}"))?;
            docs.insert(
                alias.clone(),
                Document {
                    lines: text.lines().count(),
                    text,
                },
            );
        }
        Ok(WorkspaceSnapshot(Arc::new(docs)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    file: String,
    start: usize,
    end: usize,
}

fn read(docs: &Documents, range: Range) -> Result<Value> {
    let Range { file, start, end } = range;
    let doc = docs.get(&file).context("unknown workspace alias")?;
    ensure!(
        start > 0 && start <= end && end <= doc.lines,
        "invalid line range"
    );
    ensure!(end - start < MAX_LINES, "request at most 200 lines");
    let lines: Vec<_> = doc
        .text
        .lines()
        .skip(start - 1)
        .take(end - start + 1)
        .collect();
    ensure!(
        lines.iter().map(|s| s.len()).sum::<usize>() <= MAX_OUTPUT,
        "range too large"
    );
    let value = json!({"file":file,"start":start,"end":end,"lines":lines});
    ensure!(
        serde_json::to_vec(&value)?.len() <= MAX_OUTPUT,
        "range too large"
    );
    Ok(value)
}

fn find(docs: &Documents, query: &str) -> Result<Value> {
    ensure!(
        (1..=256).contains(&query.len()) && !query.contains(['\r', '\n', '\0']),
        "expected single-line literal of 1..256 bytes"
    );
    let mut rows = Vec::new();
    for (file, doc) in docs {
        for (index, line) in doc.text.lines().enumerate() {
            if let Some(offset) = line.find(query) {
                if rows.len() == MAX_RESULTS {
                    return Ok(json!({"matches":rows,"truncated":true}));
                }
                rows.push(
                    json!({"file":file,"line":index+1,"column":line[..offset].chars().count()+1}),
                );
            }
        }
    }
    Ok(json!({"matches":rows,"truncated":false}))
}

enum Operation {
    List,
    Read,
    Find,
}
struct Query(Operation, Arc<Documents>);

#[async_trait]
impl Tool for Query {
    async fn call(&self, input: Value) -> Result<Value> {
        match self.0 {
            Operation::List => {
                let files: Vec<_> = self
                    .1
                    .iter()
                    .map(
                        |(name, doc)| json!({"file":name,"lines":doc.lines,"bytes":doc.text.len()}),
                    )
                    .collect();
                Ok(json!({"files":files}))
            }
            Operation::Read => read(&self.1, serde_json::from_value(input)?),
            Operation::Find => find(&self.1, input["query"].as_str().context("expected query")?),
        }
    }
}

#[async_trait]
impl Plugin for Workspace {
    fn manifest(&self) -> Manifest {
        Manifest::new("workspace").requires::<Registry>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        self.snapshot(None).await?.install(ctx).await
    }
}

#[async_trait]
impl Plugin for WorkspaceSnapshot {
    fn manifest(&self) -> Manifest {
        Manifest::new("workspace").requires::<Registry>()
    }

    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let registry = ctx.require::<Registry>()?;
        let docs = &self.0;
        for (op, name, description, properties, required) in [
            (
                Operation::List,
                "workspace_list",
                "List available text aliases, byte sizes and line counts.",
                json!({}),
                json!([]),
            ),
            (
                Operation::Read,
                "workspace_read",
                "Read an alias by inclusive 1-based lines. Maximum 200 lines and 32 KiB JSON.",
                json!({"file":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"}}),
                json!(["file", "start", "end"]),
            ),
            (
                Operation::Find,
                "workspace_find",
                "Find a case-sensitive literal across aliases. First occurrence per line, up to 64 matching lines. Lines and Unicode columns start at 1.",
                json!({"query":{"type":"string"}}),
                json!(["query"]),
            ),
        ] {
            let spec = Spec {
                name: name.into(),
                description: description.into(),
                schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
            };
            registry.register(ctx.scope(), spec, Arc::new(Query(op, docs.clone())))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tools;
    use std::time::Duration;
    use x_kernel::Kernel;

    fn fixture(name: &str) -> Result<(PathBuf, Workspace)> {
        let path = std::env::temp_dir().join(format!("x-workspace-{}-{name}", std::process::id()));
        std::fs::File::create_new(&path)?;
        Ok((
            path.clone(),
            Workspace {
                files: BTreeMap::from([("notes".into(), path)]),
            },
        ))
    }

    #[tokio::test]
    async fn only_registered_aliases_expose_the_installed_snapshot() -> Result<()> {
        let (path, workspace) = fixture("snapshot")?;
        fs::write(&path, "标题\r\n世界.* foo\nlast\n").await?;
        let mut kernel = Kernel::default();
        kernel
            .replace(vec![Box::new(workspace), Box::new(Tools(vec![]))])
            .await?;
        fs::remove_file(&path).await?;
        let registry = kernel.current().unwrap().service::<Registry>()?;
        let timeout = Duration::from_secs(1);
        assert!(
            registry
                .invoke("workspace_list", json!({}), timeout)
                .await
                .is_err()
        );
        registry.permit([
            "workspace_list".into(),
            "workspace_find".into(),
            "workspace_read".into(),
        ]);
        let listed = registry
            .invoke("workspace_list", json!({}), timeout)
            .await?;
        assert_eq!(listed["files"][0]["file"], "notes");
        assert_eq!(listed["files"][0]["lines"], 3);
        assert!(!listed.to_string().contains("snapshot"));
        let result = registry
            .invoke("workspace_find", json!({"query":".*"}), timeout)
            .await?;
        assert_eq!(
            result,
            json!({"matches":[{"file":"notes","line":2,"column":3}],"truncated":false})
        );
        let lines = registry
            .invoke(
                "workspace_read",
                json!({"file":"notes","start":1,"end":2}),
                timeout,
            )
            .await?;
        assert_eq!(lines["lines"], json!(["标题", "世界.* foo"]));
        for args in [
            json!({"file":"../notes","start":1,"end":2}),
            json!({"file":"notes","start":0,"end":1}),
            json!({"file":"notes","start":2,"end":1}),
            json!({"file":"notes","start":1,"end":4}),
            json!({"file":"notes","start":1,"end":1,"path":"notes"}),
        ] {
            assert!(
                registry
                    .invoke("workspace_read", args, timeout)
                    .await
                    .is_err()
            );
        }
        kernel.shutdown().await?;
        assert!(registry.list().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn installation_rejects_invalid_content_and_limits() -> Result<()> {
        let (path, workspace) = fixture("validation")?;
        for bytes in [vec![0xff], vec![0], vec![b'a'; MAX_FILE + 1]] {
            fs::write(&path, bytes).await?;
            assert!(workspace.snapshot(None).await.is_err());
        }
        fs::write(&path, vec![b'a'; MAX_FILE]).await?;
        let large = Workspace {
            files: (0..5).map(|n| (format!("file{n}"), path.clone())).collect(),
        };
        assert!(large.snapshot(None).await.is_err());
        fs::remove_file(&path).await?;
        assert!(workspace.snapshot(None).await.is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nonexistent", &path)?;
            assert!(matches!(workspace.snapshot(None).await,
                Err(error) if error.to_string().contains("expected regular file")));

            fs::remove_file(path).await?;
        }
        Ok(())
    }

    #[test]
    fn limits_search_and_read_results() -> Result<()> {
        let text = "foo foo\n".repeat(201) + &"x".repeat(MAX_OUTPUT + 1);
        let docs = BTreeMap::from([("notes".into(), Document { text, lines: 202 })]);
        let hits = find(&docs, "foo")?;
        assert_eq!(hits["truncated"], true);
        assert_eq!(hits["matches"].as_array().unwrap().len(), MAX_RESULTS);
        assert!(find(&docs, "").is_err());
        assert!(find(&docs, "foo\n").is_err());
        for (start, end) in [(1, 201), (202, 202)] {
            assert!(
                read(
                    &docs,
                    Range {
                        file: "notes".into(),
                        start,
                        end
                    }
                )
                .is_err()
            );
        }
        Ok(())
    }
}
