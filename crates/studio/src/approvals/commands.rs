//! Operator-defined aliases expand only to trusted fixed argument vectors.
//! Only the approved text snapshot goes to stdin. Paths are never arguments.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap, fs::File, io::Read, os::unix::fs::MetadataExt, path::Path,
    process::Stdio, time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

pub(super) type Commands = BTreeMap<String, Recipe>;
type Identity = (u64, u64, i64, i64);

#[derive(serde::Serialize)]
pub(super) struct Recipe {
    pub argv: Vec<String>,
    identity: Option<Identity>,
}

fn identity(argv: &[String]) -> Result<Identity> {
    let meta = Path::new(&argv[0]).metadata()?;
    Ok((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
}
const STANDARD: [&str; 4] = ["wc", "sort", "uniq", "cksum"];

pub(super) fn custom(name: &str) -> bool {
    !STANDARD.contains(&name)
}

fn check(argv: &[String], root: &Path, data: &Path) -> Result<()> {
    ensure!(
        (1..=32).contains(&argv.len())
            && argv
                .iter()
                .all(|arg| arg.len() <= 1024
                    && arg.chars().all(|c| c.is_ascii_graphic() || c == ' ')),
        "expected a fixed executable and printable ASCII arguments"
    );
    let binary = Path::new(&argv[0]);
    ensure!(binary.is_absolute(), "review executable must be absolute");
    let resolved = binary.canonicalize()?;
    let meta = resolved.metadata()?;
    ensure!(
        meta.is_file()
            && meta.mode() & 0o111 != 0
            && meta.mode() & 0o6002 == 0
            && !resolved.starts_with(root)
            && !resolved.starts_with(data)
            && !binary.starts_with(root)
            && !binary.starts_with(data),
        "review executable must be trusted and outside writable directories"
    );
    Ok(())
}

pub(super) fn load(config: Option<&Path>, root: &Path, data: &Path) -> Result<Commands> {
    let mut commands: Commands = STANDARD
        .into_iter()
        .map(|name| {
            (
                name.into(),
                Recipe {
                    argv: vec![format!("/usr/bin/{name}")],
                    identity: None,
                },
            )
        })
        .collect();
    let Some(config) = config else {
        return Ok(commands);
    };
    let root = root.canonicalize()?;
    let data = data.canonicalize()?;
    let path = config.canonicalize()?;
    ensure!(
        !path.starts_with(&root) && !path.starts_with(&data) && path.is_file(),
        "keep review recipes outside the writable project and Studio data"
    );
    let mut bytes = Vec::new();
    File::open(path)?.take(16_385).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 16_384, "review recipes exceed 16 KiB");
    let extra: BTreeMap<String, Vec<String>> = serde_json::from_slice(&bytes)?;
    ensure!(extra.len() <= 16, "too many review commands");
    for (name, argv) in extra {
        ensure!(
            (1..=40).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                && !commands.contains_key(&name),
            "invalid review command alias or arguments"
        );
        check(&argv, &root, &data)?;
        let identity = Some(identity(&argv)?);
        commands.insert(name, Recipe { argv, identity });
    }
    Ok(commands)
}

pub(super) async fn run(recipe: &Recipe, input: &str) -> Result<String> {
    let argv = &recipe.argv;
    if let Some(id) = recipe.identity {
        ensure!(id == identity(argv)?, "review executable changed");
    }
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().context("missing stdin")?;
    let write = async move {
        let result = stdin.write_all(input.as_bytes()).await;
        // head may close the pipe after reading only the requested lines.
        if result
            .as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
        {
            Ok(())
        } else {
            result
        }
    };
    let stdout = child.stdout.take().context("missing stdout")?;
    let mut output = Vec::new();
    let (_, _, status) = timeout(Duration::from_secs(3), async {
        let mut reader = stdout.take(24 * 1024 + 1);
        tokio::try_join!(write, reader.read_to_end(&mut output), child.wait())
    })
    .await??;
    ensure!(status.success(), "command failed");
    let output = String::from_utf8(output)?;
    super::files::check_text(&output)?;
    Ok(output)
}

#[test]
fn command_requires_explicit_trusted_executable() {
    let root = Path::new("/tmp/project");
    let data = Path::new("/tmp/data");
    for argv in [
        vec![],
        vec!["./app"],
        vec!["wc"],
        vec!["/usr/bin/wc", "\n"],
        vec!["/usr/bin/wc", "\0"],
    ] {
        assert!(
            check(
                &argv.into_iter().map(str::to_string).collect::<Vec<_>>(),
                root,
                data
            )
            .is_err()
        );
    }
}
