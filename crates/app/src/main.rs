#![forbid(unsafe_code)]
mod console;
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;
use tokio::fs;
use x_agent::{Checkpoint, JsonFile, Runtime, Snapshot, Status};
use x_app::{Config, Durable, Journal};
use x_kernel::Kernel;

const USAGE: &str = "Usage:
  x-app run PROFILE CHECKPOINT TASK
  x-app resume PROFILE CHECKPOINT
  x-app run PROFILE CHECKPOINT [TASK] --resume
  x-app trace CHECKPOINT
  x-app check PROFILE";

enum Start<'a> {
    New(&'a str),
    Resume(Option<&'a str>),
}

fn display(snapshot: &Snapshot) -> Result<()> {
    match &snapshot.agents.get(&1).context("missing root")?.status {
        Status::Done(text) => println!("{text}"),
        status @ (Status::Failed(_) | Status::Cancelled) => bail!(
            "root: {status:?}\nThis session has ended. Resume cannot retry it. To start over, use run with a new checkpoint path."
        ),
        status => bail!("root: {status:?}"),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let argv: Vec<_> = args.iter().map(String::as_str).collect();
    match argv.as_slice() {
        ["-h" | "--help" | "help"] => println!("{USAGE}"),
        ["check", profile] => {
            let config: Config = serde_json::from_slice(&fs::read(profile).await?)?;
            println!("{}", serde_json::to_string_pretty(&config.plan()?)?);
        }
        ["trace", checkpoint] => {
            for row in Journal::reader(Path::new(checkpoint))?.trace().await? {
                println!("{row}");
            }
        }
        ["resume", profile, checkpoint] | ["run", profile, checkpoint, "--resume"] => {
            run(profile, checkpoint, Start::Resume(None)).await?;
        }
        ["run", profile, checkpoint, task, "--resume"] => {
            run(profile, checkpoint, Start::Resume(Some(task))).await?;
        }
        ["run", profile, checkpoint, task] => run(profile, checkpoint, Start::New(task)).await?,
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

async fn restore(snapshot: &JsonFile, exists: bool, task: Option<&str>) -> Result<Snapshot> {
    let state = if exists {
        Journal::reader(&snapshot.0)?.load().await?
    } else {
        let raw = fs::read(&snapshot.0).await.with_context(|| {
            format!(
                "cannot resume checkpoint {}. Check the path or start a new session with run",
                snapshot.0.display()
            )
        })?;
        let legacy: serde_json::Value = serde_json::from_slice(&raw)?;
        ensure!(
            legacy.get("in_flight").is_none(),
            "missing session database, restore the .sqlite sidecar"
        );
        serde_json::from_value(legacy)?
    };
    if let Some(task) = task {
        ensure!(
            state.agents.get(&1).context("missing root")?.task == task,
            "task differs from the saved task. Use a new checkpoint path for a different task."
        );
    }
    if exists {
        // Repair the export only after checking the caller selected the right session.
        snapshot.save(&state).await?;
    }
    Ok(state)
}

async fn run(profile: &str, checkpoint: &str, start: Start<'_>) -> Result<()> {
    let snapshot = JsonFile(checkpoint.into());
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{checkpoint}.lock"))
        .with_context(|| format!("cannot open checkpoint lock for {checkpoint}. Check the parent directory and its permissions"))?;
    lock.try_lock().context("checkpoint is already in use")?;
    let exists = fs::try_exists(format!("{checkpoint}.sqlite")).await?;
    let state = match start {
        Start::New(task) => {
            ensure!(
                !exists && !fs::try_exists(&snapshot.0).await?,
                "checkpoint exists at {checkpoint}{}\nTo continue the saved task, append --resume to the same command. For a new run, choose a different checkpoint path.",
                if exists { ".sqlite" } else { "" }
            );
            Snapshot::new(task)
        }
        Start::Resume(task) => restore(&snapshot, exists, task).await?,
    };
    if state.complete() {
        return display(&state);
    }
    let config: Config = serde_json::from_slice(&fs::read(profile).await?)?;
    config.plan()?;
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
