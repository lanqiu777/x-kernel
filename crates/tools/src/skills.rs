use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tokio::{fs, io::AsyncReadExt};

/// Discover only direct children. Loading a document never executes scripts.
#[derive(Default)]
pub struct Skills(BTreeMap<String, PathBuf>);
impl Skills {
    pub async fn discover(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let mut dir = fs::read_dir(&root).await?;
        let mut index = BTreeMap::new();
        while let Some(entry) = dir.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                continue;
            }
            let path = entry.path().join("SKILL.md");
            if let Ok(meta) = fs::symlink_metadata(&path).await
                && meta.is_file()
            {
                index.insert(
                    entry
                        .file_name()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("non-UTF8 skill name"))?,
                    path,
                );
            }
        }
        Ok(Self(index))
    }
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }
    pub async fn load(&self, name: &str) -> Result<String> {
        let path = self.0.get(name).context("unknown skill")?;
        ensure!(
            &fs::canonicalize(path).await? == path,
            "skill location changed"
        );
        let mut text = String::new();
        fs::File::open(path)
            .await?
            .take(65537)
            .read_to_string(&mut text)
            .await?;
        ensure!(text.len() <= 65536, "skill exceeds 64 KiB");
        Ok(text)
    }
}
