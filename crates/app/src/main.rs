#![forbid(unsafe_code)]
mod console;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use tokio::fs;
use x_agent::{Checkpoint, JsonFile, Runtime, Snapshot, Status};
use x_app::{Config, Durable, Journal};
use x_kernel::Kernel;

fn display(snapshot: &Snapshot) -> Result<()> {
    match &snapshot.agents.get(&1).context("missing root")?.status {
        Status::Done(text) => println!("{text}"),
        status => anyhow::bail!("root: {status:?}"),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 3 && args[1] == "check" {
        let config: Config = serde_json::from_slice(&fs::read(&args[2]).await?)?;
        println!("{}", serde_json::to_string_pretty(&config.plan()?)?);
        return Ok(());
    }
    if args.len() == 3 && args[1] == "trace" {
        for row in Journal::reader(Path::new(&args[2]))?.trace().await? {
            println!("{row}");
        }
        return Ok(());
    }
    let new = args.len() == 5 && args[1] == "run";
    ensure!(
        new || (args.len() == 4 && args[1] == "resume"),
        "usage: x-app run PROFILE CHECKPOINT TASK | x-app resume PROFILE CHECKPOINT | x-app trace CHECKPOINT | x-app check PROFILE"
    );
    let snapshot = JsonFile(PathBuf::from(&args[3]));
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{}.lock", args[3]))?;
    lock.try_lock().context("checkpoint is already in use")?;
    let exists = fs::try_exists(format!("{}.sqlite", args[3])).await?;
    let state = if new {
        ensure!(
            !exists && !fs::try_exists(&snapshot.0).await?,
            "checkpoint exists, use resume or a new path"
        );
        Snapshot::new(&args[4])
    } else if exists {
        let state = Journal::reader(&snapshot.0)?.load().await?;
        // Repair a missing or stale export even for a completed session.
        snapshot.save(&state).await?;
        state
    } else {
        let raw = fs::read(&snapshot.0).await?;
        let legacy: serde_json::Value = serde_json::from_slice(&raw)?;
        ensure!(
            legacy.get("in_flight").is_none(),
            "missing session database, restore the .sqlite sidecar"
        );
        serde_json::from_value(legacy)?
    };
    if state.complete() {
        return display(&state);
    }
    let config: Config = serde_json::from_slice(&fs::read(&args[2]).await?)?;
    let journal = Journal::open(&snapshot.0, !exists)?;
    let store = Durable {
        journal: journal.clone(),
        snapshot,
    };
    if !exists {
        store.save(&state).await?;
    }
    let mut kernel = Kernel::default();
    config
        .mount_with_journal(
            &mut kernel,
            std::env::var("X_KERNEL_API_KEY").unwrap_or_default(),
            Some(journal),
        )
        .await?;
    let result = async {
        let runtime = kernel.current().unwrap().service::<Runtime>()?;
        let (team, handle) = runtime.team(state)?;
        console::start(handle);
        display(&team.run(&store).await?)
    }
    .await;
    kernel.shutdown().await?;
    result
}
