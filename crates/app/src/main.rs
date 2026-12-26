#![forbid(unsafe_code)]
mod console;
use anyhow::{Context, Result, bail};
use std::path::Path;
use tokio::fs;
use x_agent::{Snapshot, Status};
use x_app::{Application, Config, Journal, Session};

const USAGE: &str = "Usage:
  x-app run PROFILE CHECKPOINT TASK
  x-app resume PROFILE CHECKPOINT
  x-app run PROFILE CHECKPOINT [TASK] --resume
  x-app follow-up PROFILE CHECKPOINT TEXT
  x-app trace CHECKPOINT
  x-app check PROFILE";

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
            run(Application::resume_from_file(profile, checkpoint, None).await?).await?;
        }
        ["run", profile, checkpoint, task, "--resume"] => {
            run(Application::resume_from_file(profile, checkpoint, Some(task)).await?).await?;
        }
        ["run", profile, checkpoint, task] => {
            let app = Application::from_file(profile).await?;
            run(app.session(checkpoint, task).await?).await?;
        }
        ["follow-up", profile, checkpoint, text] => {
            let app = Application::from_file(profile).await?;
            run(app.follow_up(checkpoint, text).await?).await?;
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

async fn run(session: Session) -> Result<()> {
    if let Some(handle) = session.handle() {
        console::start(handle);
    }
    display(&session.run().await?)
}
