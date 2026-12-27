//! Optional local daemon. Reconnect via a same-user Unix socket. Neither the
//! Studio URL nor a PID to signal is written to disk.
use anyhow::{Context, Result, bail, ensure};
use rustix::process::geteuid;
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    process::Command,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const SOCKET: &str = ".studio.sock";

pub async fn command(args: &[String]) -> Result<bool> {
    match args.first().map(String::as_str) {
        Some("start") => {
            ensure!(
                !args[1..].iter().any(|a| a == "--demo"),
                "use --demo in the foreground"
            );
            let mut child = Command::new(std::env::current_exe()?)
                .arg("--background-child")
                .args(&args[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let mut lines =
                BufReader::new(child.stdout.take().context("missing startup channel")?).lines();
            let line = match timeout(Duration::from_secs(60), lines.next_line()).await {
                Ok(Ok(Some(line))) => line,
                _ => {
                    let _ = child.kill().await;
                    bail!("Studio failed to start. Retry in the foreground");
                }
            };
            if !line.starts_with("http://127.0.0.1:") || !line.contains("#token=") {
                let _ = child.kill().await;
                bail!("{line}");
            }
            println!("{line}");
            eprintln!("Studio 已在后台运行。请勿分享链接。使用 x-studio stop [DIRECTORY] 停止。");
        }
        Some(action @ ("status" | "open" | "stop")) => {
            ensure!(args.len() <= 2, "x-studio {action} [DIRECTORY]");
            let dir = match args.get(1) {
                Some(path) => path.into(),
                None => crate::launch::default_dir()?,
            };
            let mut stream = UnixStream::connect(dir.join(SOCKET))
                .await
                .with_context(|| format!("no background Studio in {}", dir.display()))?;
            ensure!(
                stream.peer_cred()?.uid() == geteuid().as_raw(),
                "different Studio owner"
            );
            stream
                .write_u8(match action {
                    "stop" => b'x',
                    "open" => b'o',
                    _ => b's',
                })
                .await?;
            let mut reply = String::new();
            timeout(
                Duration::from_secs(4),
                stream.take(256).read_to_string(&mut reply),
            )
            .await??;
            ensure!(!reply.is_empty(), "missing Studio reply");
            if action == "stop" {
                let lock = fs::File::options()
                    .write(true)
                    .open(dir.join(".studio.lock"))?;
                timeout(Duration::from_secs(25), async {
                    while lock.try_lock().is_err() {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                })
                .await
                .context("still shutting down, check status")?;
                println!("Studio 已停止");
            } else {
                println!("{reply}");
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub struct Socket(PathBuf);
impl Drop for Socket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// Called only after acquiring the exclusive directory lease.
pub fn serve(dir: &Path, url: String, shutdown: CancellationToken) -> Result<Socket> {
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "background mode requires a private data directory (0700) owned by you"
    );
    let path = dir.join(SOCKET);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if !meta.file_type().is_socket() {
            bail!("unexpected file in place of Studio socket");
        }
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)
        .context("cannot bind control socket, try a shorter data directory")?;
    tokio::spawn(async move {
        loop {
            let accepted =
                tokio::select! {_=shutdown.cancelled()=>break, pair=listener.accept()=>pair};
            let Ok((mut stream, _)) = accepted else { break };
            if !stream
                .peer_cred()
                .is_ok_and(|c| c.uid() == geteuid().as_raw())
            {
                continue;
            }
            let _ = timeout(Duration::from_secs(2), async {
                match stream.read_u8().await {
                    Ok(b'o') => stream.write_all(url.as_bytes()).await,
                    Ok(b's') => stream.write_all(b"running").await,
                    Ok(b'x') => {
                        let reply = stream.write_all(b"stopping").await;
                        shutdown.cancel();
                        reply
                    }
                    _ => Ok(()),
                }
            })
            .await;
        }
    });
    Ok(Socket(path))
}
