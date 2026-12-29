use crate::Snapshot;
use anyhow::{Context, Result};
use async_trait::async_trait;
use std::path::PathBuf;
use tokio::{fs, io::AsyncWriteExt};

/// Persistence boundary for the scheduler. A save failure stops the run before the pending acknowledgement.
#[async_trait]
pub trait Checkpoint: Send + Sync {
    /// Persist a consistent point before sending acknowledgements or launching jobs.
    async fn save(&self, state: &Snapshot) -> Result<()>;

    /// Persist the decisions leading to this snapshot in the same commit.
    /// Existing checkpoint implementations may ignore diagnostic records.
    async fn save_observed(&self, state: &Snapshot, _events: &[crate::Decision]) -> Result<()> {
        self.save(state).await
    }
}
/// No-op checkpoint for ephemeral execution. No state is retained for restart.
pub struct Memory;
#[async_trait]
impl Checkpoint for Memory {
    async fn save(&self, _: &Snapshot) -> Result<()> {
        Ok(())
    }
}

/// Single writer per path. Never share a checkpoint between simultaneous runs.
pub struct JsonFile(pub PathBuf);
impl JsonFile {
    /// Deserialize a saved snapshot. [crate::Runtime::team] validates it against the current limits.
    pub async fn load(&self) -> Result<Snapshot> {
        serde_json::from_slice(&fs::read(&self.0).await?).context("invalid team snapshot")
    }
}
#[async_trait]
impl Checkpoint for JsonFile {
    async fn save(&self, state: &Snapshot) -> Result<()> {
        let data = serde_json::to_vec(state)?;
        let mut temp = self.0.as_os_str().to_owned();
        temp.push(format!(".{}.tmp", std::process::id()));
        let temp = PathBuf::from(temp);
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut f = options.open(&temp).await?;
        let result = async {
            f.write_all(&data).await?;
            f.sync_all().await?;
            drop(f);
            fs::rename(&temp, &self.0).await
        }
        .await;
        if result.is_err() {
            let _ = fs::remove_file(&temp).await;
        }
        result.context("commit snapshot")
    }
}
