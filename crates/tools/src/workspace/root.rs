//! Trusted hosts select a directory once. No process-wide current-directory
//! changes, path-based reopens or symlink-following below this descriptor.
use anyhow::Result;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use {
    anyhow::{Context, ensure},
    std::sync::Arc,
};

/// Pinned directory used for descriptor-relative snapshot loading on Unix.
#[derive(Clone)]
pub struct WorkspaceRoot {
    path: PathBuf,
    #[cfg(unix)]
    dir: Arc<std::fs::File>,
}

impl WorkspaceRoot {
    /// The host chooses the root; it may itself be a symlink (e.g. macOS /tmp).
    /// Its target remains pinned for the lifetime of this value.
    #[cfg(unix)]
    pub async fn open(root: impl AsRef<Path>) -> Result<Self> {
        use rustix::fs::{Mode, OFlags, open};
        let path = tokio::fs::canonicalize(root.as_ref())
            .await
            .with_context(|| format!("cannot resolve workspace {}", root.as_ref().display()))?;
        tokio::task::spawn_blocking(move || {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let fd = open(&path, flags, Mode::empty())
                .with_context(|| format!("cannot open workspace {}", path.display()))?;
            Ok(Self {
                path,
                dir: Arc::new(fd.into()),
            })
        })
        .await?
    }

    /// Canonical host path at the time the directory was opened.
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(unix)]
    pub(super) async fn file(&self, relative: &Path) -> Result<tokio::fs::File> {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
        use std::path::Component;
        let dir = self.dir.clone();
        let path = relative.to_path_buf();
        let file = tokio::task::spawn_blocking(move || {
            let mut parent = dir;
            let mut parts = path.components().peekable();
            let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
            while let Some(component) = parts.next() {
                let name = match component {
                    Component::CurDir => continue,
                    Component::Normal(name) => name,
                    _ => anyhow::bail!("workspace alias must be relative without '..'"),
                };
                if parts.peek().is_none() {
                    // Reject devices and FIFOs before opening. Check the actual
                    // descriptor too, in case the leaf was replaced meanwhile.
                    let st = statat(&*parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
                    ensure!(
                        FileType::from_raw_mode(st.st_mode) == FileType::RegularFile,
                        "expected regular workspace file"
                    );
                    let file: std::fs::File = openat(&*parent, name, flags, Mode::empty())?.into();
                    ensure!(
                        file.metadata()?.is_file(),
                        "expected regular workspace file"
                    );
                    return Ok(file);
                }
                let fd = openat(&*parent, name, flags | OFlags::DIRECTORY, Mode::empty())?;
                parent = Arc::new(fd.into());
            }
            anyhow::bail!("missing workspace file name")
        })
        .await??;
        Ok(tokio::fs::File::from_std(file))
    }

    // Never downgrade to a canonicalize-then-open check on unsupported hosts.
    /// Refuse named roots on platforms without descriptor-relative traversal.
    #[cfg(not(unix))]
    pub async fn open(_root: impl AsRef<Path>) -> Result<Self> {
        anyhow::bail!("named workspaces require Unix")
    }

    #[cfg(not(unix))]
    pub(super) async fn file(&self, _relative: &Path) -> Result<tokio::fs::File> {
        anyhow::bail!("named workspaces require Unix")
    }
}
