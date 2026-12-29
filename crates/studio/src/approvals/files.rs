//! Descriptor-relative text operations. Model paths are never passed to a
//! shell, resolved against the process cwd, or followed through links.
use anyhow::{Context, Result, ensure};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, linkat, open, openat, renameat, statat, unlinkat,
};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

const LIMIT: usize = 24 * 1024;

pub struct Root {
    dir: File,
    pub fingerprint: String,
}

fn flags() -> OFlags {
    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK
}

pub fn check_text(s: &str) -> Result<()> {
    ensure!(
        s.len() <= LIMIT
            && !s
                .chars()
                .any(|c| (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "unsupported text"
    );
    Ok(())
}

fn check_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 512
            && path.split('/').all(|part| !part.trim().is_empty()
                && !part.starts_with('.')
                && part
                    .chars()
                    .all(|c| c.is_alphanumeric() || "-_ .".contains(c))),
        "invalid relative path"
    );
    let lower = path.to_ascii_lowercase();
    ensure!(
        ![
            ".pem",
            ".key",
            ".p12",
            ".sqlite",
            ".sqlite3",
            ".env",
            "id_rsa",
            "id_ed25519",
            "credentials",
            "credentials.json"
        ]
        .iter()
        .any(|suffix| lower.ends_with(suffix)),
        "protected path"
    );
    Ok(())
}

#[derive(PartialEq)]
pub struct Snapshot {
    parent: (u64, u64),
    file: Option<(u64, u64, u32)>,
    pub text: Option<String>,
}

impl Root {
    pub fn open(path: &Path, data: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let data = data.canonicalize()?;
        ensure!(
            path.parent().is_some() && !path.starts_with(&data) && !data.starts_with(&path),
            "choose a review root separate from Studio data"
        );
        let dir: File = open(&path, flags() | OFlags::DIRECTORY, Mode::empty())?.into();
        let meta = dir.metadata()?;
        let fingerprint = format!("{}:{}:{}", meta.dev(), meta.ino(), path.display());
        Ok(Self { dir, fingerprint })
    }

    fn parent<'a>(&self, path: &'a str) -> Result<(File, &'a str)> {
        check_path(path)?;
        let mut parts = path.split('/');
        let name = parts.next_back().context("missing filename")?;
        let mut dir = self.dir.try_clone()?;
        for part in parts {
            dir = openat(&dir, part, flags() | OFlags::DIRECTORY, Mode::empty())?.into();
        }
        Ok((dir, name))
    }

    pub fn read(&self, path: &str) -> Result<Snapshot> {
        let (dir, name) = self.parent(path)?;
        Snapshot::load(&dir, name)
    }

    /// Compare both the existing content and the parent identity at commit.
    /// Publish a new file without clobbering a concurrent creator. Replacement
    /// is atomic but callers must exclude uncooperative local writers.
    pub fn replace(&self, path: &str, old: &Snapshot, body: &str) -> Result<()> {
        check_text(body)?;
        let (dir, name) = self.parent(path)?;
        ensure!(&Snapshot::load(&dir, name)? == old, "file changed");
        let tmp = format!(".x-review-{}", crate::random_hex::<16>()?);
        let mut file: File = openat(
            &dir,
            tmp.as_str(),
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )?
        .into();
        let result = (|| -> Result<()> {
            file.write_all(body.as_bytes())?;
            if let Some((_, _, mode)) = old.file {
                file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
            }
            file.sync_all()?;
            ensure!(&Snapshot::load(&dir, name)? == old, "file changed");
            if old.file.is_some() {
                renameat(&dir, tmp.as_str(), &dir, name)?;
            } else {
                linkat(&dir, tmp.as_str(), &dir, name, AtFlags::empty())?;
            }
            Ok(())
        })();
        if result.is_err() || old.file.is_none() {
            let _ = unlinkat(&dir, tmp.as_str(), AtFlags::empty());
        }
        result
    }
}

impl Snapshot {
    fn load(dir: &File, name: &str) -> Result<Self> {
        let meta = dir.metadata()?;
        let parent = (meta.dev(), meta.ino());
        let st = match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(rustix::io::Errno::NOENT) => {
                return Ok(Self {
                    parent,
                    file: None,
                    text: None,
                });
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            FileType::from_raw_mode(st.st_mode) == FileType::RegularFile,
            "not a regular file"
        );
        let file: File = openat(dir, name, flags(), Mode::empty())?.into();
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.len() <= LIMIT as u64,
            "unsupported file"
        );
        let mut body = String::new();
        file.take(LIMIT as u64 + 1).read_to_string(&mut body)?;
        check_text(&body)?;
        Ok(Self {
            parent,
            file: Some((meta.dev(), meta.ino(), meta.mode())),
            text: Some(body),
        })
    }
}

#[test]
fn replace_is_confined_and_refuses_stale_snapshots() -> Result<()> {
    use std::{fs, os::unix::fs::symlink};
    let temp = std::env::temp_dir().join(crate::random_hex::<16>()?);
    fs::create_dir_all(temp.join("root/sub"))?;
    fs::create_dir(temp.join("data"))?;
    let root = Root::open(&temp.join("root"), &temp.join("data"))?;
    let missing = root.read("sub/file")?;
    root.replace("sub/file", &missing, "one")?;
    assert!(root.replace("sub/file", &missing, "overwrite").is_err());
    let old = root.read("sub/file")?;
    fs::write(temp.join("root/sub/file"), "external")?;
    assert!(root.replace("sub/file", &old, "lost").is_err());
    assert_eq!(root.read("sub/file")?.text.as_deref(), Some("external"));
    fs::hard_link(temp.join("root/sub/file"), temp.join("root/alias"))?;
    symlink("../data", temp.join("root/link"))?;
    symlink("sub/file", temp.join("root/leaf"))?;
    for name in [
        "../file",
        "/file",
        ".env",
        "sub/.git/config",
        "link/target",
        "leaf",
        "sub/file",
        "alias",
    ] {
        assert!(root.read(name).is_err(), "{name}");
    }
    fs::remove_dir_all(temp)?;
    Ok(())
}
