#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use tokio::fs;
use x_agent::{Control, JsonFile, Runtime, Snapshot, Status};
use x_app::Config;
use x_kernel::Kernel;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        args.len() == 4 || args.len() == 5,
        "usage: x-app run PROFILE CHECKPOINT TASK | x-app resume PROFILE CHECKPOINT"
    );
    let store = JsonFile(PathBuf::from(&args[3]));
    // Lock a stable sidecar: the checkpoint inode changes on atomic rename.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{}.lock", args[3]))?;
    lock.try_lock().context("checkpoint is already in use")?;
    let state = match args[1].as_str() {
        "run" if args.len() == 5 => {
            ensure!(
                !fs::try_exists(&store.0).await?,
                "checkpoint exists, use resume or a new path"
            );
            Snapshot::new(&args[4])
        }
        "resume" if args.len() == 4 => store.load().await?,
        _ => anyhow::bail!("invalid command"),
    };
    let config: Config = serde_json::from_slice(&fs::read(&args[2]).await?)?;
    let mut kernel = Kernel::default();
    config
        .mount(
            &mut kernel,
            std::env::var("X_KERNEL_API_KEY").unwrap_or_default(),
        )
        .await?;
    let result = async {
        let runtime = kernel.current().unwrap().service::<Runtime>()?;
        let (team, handle) = runtime.team(state)?;
        // Tokio stdin is backed by an uncancellable blocking task. An idle
        // terminal must not hold runtime shutdown open once the run ends.
        let executor = tokio::runtime::Handle::current();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                let command = match line.as_str() {
                    "/cancel" => Control::Cancel(1),
                    "/pause" => Control::Pause(1),
                    "/resume" => Control::Resume(1),
                    _ => Control::User(1, line),
                };
                if let Err(e) = executor.block_on(handle.send(command)) {
                    eprintln!("{e}");
                    break;
                }
            }
        });
        let result = team.run(&store).await;
        let snapshot = result?;
        match &snapshot.agents.get(&1).context("missing root")?.status {
            Status::Done(text) => println!("{text}"),
            status => anyhow::bail!("root: {status:?}"),
        }
        Ok(())
    }
    .await;
    kernel.shutdown().await?;
    result
}
