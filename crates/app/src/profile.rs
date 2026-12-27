//! File-backed profiles have a deterministic base, independent of the shell.
//! The project convention places profiles directly under PROJECT/profiles/.
use crate::{Application, Config};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};
use tokio::fs;
use x_tools::{Workspace, WorkspaceRoot};

fn resolve(files: &mut Workspace, base: &Path) {
    for path in files.files.values_mut() {
        *path = base.join(&*path);
    }
}

impl Config {
    /// Parse the trusted profile and plan role settings without reading
    /// credentials, inspecting the workspace or starting plugins.
    pub async fn plan_file(path: impl AsRef<Path>) -> Result<serde_json::Value> {
        let (config, _) = Self::load(path.as_ref()).await?;
        config.plan()
    }

    async fn load(path: &Path) -> Result<(Self, Option<Workspace>)> {
        let path = fs::canonicalize(path)
            .await
            .with_context(|| format!("cannot read profile {}", path.display()))?;
        let data = fs::read(&path)
            .await
            .with_context(|| format!("cannot read profile {}", path.display()))?;
        let mut config: Config = serde_json::from_slice(&data)
            .with_context(|| format!("invalid profile {}", path.display()))?;
        let directory = path.parent().context("missing profile directory")?;
        let base = if directory.file_name().is_some_and(|s| s == "profiles") {
            directory.parent().context("missing project directory")?
        } else {
            directory
        };
        let template = config.workspace.clone();
        if let Some(files) = &mut config.workspace {
            resolve(files, base);
        }
        if let Some(root) = &mut config.skill_root {
            *root = base.join(&*root);
        }
        Ok((config, template))
    }
}

impl Application {
    /// Resolve workspace files and skill_root relative to this profile's
    /// project. Validate resources before Studio starts listening.
    pub async fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let (config, template) = Config::load(path.as_ref()).await?;
        let mut app = Self::new(config)?;
        app.template = template;
        app.resources().await?;
        Ok(app)
    }

    /// Keep the model, skill catalog and alias allowlist, changing only the
    /// directory under which the named documents are opened. Never chdir.
    pub async fn with_workspace(&self, path: impl AsRef<Path>) -> Result<Self> {
        ensure!(
            self.config.servers.is_empty(),
            "cannot isolate external MCP processes under an alternate workspace"
        );
        let mut files = self
            .template
            .clone()
            .context("profile requires workspace.files")?;
        let root = WorkspaceRoot::open(path).await?;
        files.snapshot(Some(&root)).await?;
        resolve(&mut files, root.path());
        let mut config = (*self.config).clone();
        config.workspace = Some(files);
        Ok(Self {
            config: Arc::new(config),
            root: Some(root),
            ..self.clone()
        })
    }

    /// Opaque identity for Studio's session bindings. Paths and aliases are
    /// pinned, while document contents may change between executions.
    pub fn workspace_fingerprint(&self) -> Result<String> {
        let files = self.config.workspace.as_ref().map(|w| &w.files);
        let binding = (
            self.root.as_ref().map(WorkspaceRoot::path),
            files,
            &self.config.skill_root,
        );
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&binding)?)
        ))
    }
}
