//! Immutable catalog of trusted skill directories. Only configured names may
//! appear in a model's view. Resources are loaded explicitly, never executed.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};
use tokio::{fs, io::AsyncReadExt};

/// Parsed YAML header of a trusted skill document.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Metadata {
    /// Skill name, required to match its directory.
    pub name: String,
    /// Short model-facing explanation of when to use this skill.
    pub description: String,
    /// Dependencies that need their own explicit grants.
    pub requires: Vec<String>,
    /// Additional documents under the skill's references directory.
    pub references: Vec<String>,
}

/// A catalog of document paths and metadata. Bodies are read on demand.
#[derive(Clone, Default)]
pub struct Skills(BTreeMap<String, (PathBuf, Metadata)>);

fn parse(source: &str, dir: &str) -> Result<(Metadata, String)> {
    let source = source.replace("\r\n", "\n");
    let (mut meta, body) = if let Some(rest) = source.strip_prefix("---\n") {
        let (yaml, body) = rest
            .split_once("\n---\n")
            .context("unclosed skill metadata")?;
        (serde_yaml_ng::from_str::<Metadata>(yaml)?, body)
    } else {
        (Metadata::default(), source.as_str())
    };
    if meta.name.is_empty() {
        meta.name = dir.to_owned();
    }
    ensure!(meta.name == dir, "skill name and directory must match");
    for reference in &meta.references {
        let mut parts = Path::new(reference).components();
        ensure!(
            parts.next() == Some(Component::Normal("references".as_ref()))
                && parts.clone().next().is_some()
                && parts.all(|c| matches!(c, Component::Normal(_))),
            "invalid reference"
        );
    }
    Ok((meta, body.to_owned()))
}

async fn read(path: &Path) -> Result<String> {
    ensure!(
        fs::canonicalize(path).await? == path && fs::metadata(path).await?.is_file(),
        "resource moved or is a link"
    );
    let mut data = String::new();
    fs::File::open(path)
        .await?
        .take(65537)
        .read_to_string(&mut data)
        .await?;
    ensure!(data.len() <= 65536, "skill exceeds 64 KiB");
    Ok(data)
}

impl Skills {
    /// Index child directories containing SKILL.md and validate their headers.
    pub async fn discover(root: &Path) -> Result<Self> {
        let root = fs::canonicalize(root).await?;
        let mut dir = fs::read_dir(&root).await?;
        let mut index = BTreeMap::new();
        while let Some(entry) = dir.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                continue;
            }
            let path = entry.path().join("SKILL.md");
            if !fs::try_exists(&path).await? {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF8 skill name"))?;
            let (meta, _) =
                parse(&read(&path).await?, &name).with_context(|| format!("skill {name}"))?;
            index.insert(name, (path, meta));
        }
        Ok(Self(index))
    }
    /// Enumerate all discovered names, including ungranted skills, in sorted order.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }
    /// Fetch cached metadata or fail if the name was absent during discovery.
    pub fn metadata(&self, name: &str) -> Result<&Metadata> {
        Ok(&self.0.get(name).context("unknown skill")?.1)
    }
    /// Read the current UTF-8 skill body without front matter. The file is limited to 64 KiB.
    pub async fn load(&self, name: &str) -> Result<String> {
        let (path, _) = self.0.get(name).context("unknown skill")?;
        Ok(parse(&read(path).await?, name)?.1)
    }
    /// Read a bounded text resource listed by that skill during discovery.
    pub async fn reference(&self, name: &str, reference: &str) -> Result<String> {
        let (path, meta) = self.0.get(name).context("unknown skill")?;
        ensure!(
            meta.references.iter().any(|s| s == reference),
            "undeclared reference"
        );
        read(&path.with_file_name(reference)).await
    }
    /// Dependencies must also be explicitly granted. Resolve in stable postorder.
    pub fn order(&self, allowed: &[String]) -> Result<Vec<String>> {
        let mut pending: BTreeSet<_> = allowed.iter().cloned().collect();
        let mut ordered = vec![];
        for name in allowed {
            for dep in &self.metadata(name)?.requires {
                ensure!(pending.contains(dep), "skill {name} requires grant {dep}");
            }
        }
        while !pending.is_empty() {
            let next = pending
                .iter()
                .find(|name| {
                    self.0[*name]
                        .1
                        .requires
                        .iter()
                        .all(|d| !pending.contains(d))
                })
                .cloned()
                .context("cyclic skill dependencies")?;
            pending.remove(&next);
            ordered.push(next);
        }
        Ok(ordered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn grants_and_documents() -> Result<()> {
        let base = std::env::temp_dir().join(format!("x-skill-test-{}", std::process::id()));
        fs::create_dir(&base).await?;
        for name in ["a", "b", "c"] {
            fs::create_dir_all(base.join(name).join("references")).await?;
        }
        fs::write(
            base.join("a/SKILL.md"),
            "---\nname: a\nrequires: [b]\nreferences: [references/readme.md]\n---\nA",
        )
        .await?;
        fs::write(base.join("a/references/readme.md"), "details").await?;
        fs::write(base.join("b/SKILL.md"), "B").await?;
        fs::write(base.join("c/SKILL.md"), "---\nrequires: [c]\n---\ncycle").await?;
        let catalog = Skills::discover(&base).await?;
        assert_eq!(catalog.load("a").await?, "A");
        assert_eq!(catalog.order(&["a".into(), "b".into()])?, ["b", "a"]);
        assert!(catalog.order(&["a".into()]).is_err());
        assert!(catalog.order(&["c".into()]).is_err());
        assert_eq!(
            catalog.reference("a", "references/readme.md").await?,
            "details"
        );
        assert!(catalog.reference("a", "../b/SKILL.md").await.is_err());
        assert!(parse("---\nreferences: [references/../outside]\n---\nx", "a").is_err());
        fs::remove_dir_all(&base).await?;
        Ok(())
    }
}
