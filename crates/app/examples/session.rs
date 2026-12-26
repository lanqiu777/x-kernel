//! Run with `cargo run -p x-app --example session -- PROFILE NEW_CHECKPOINT "question" "follow-up"`.
//! Use an existing, private directory and a trusted profile. Each question may incur API charges.
use anyhow::{Result, ensure};
use std::path::Path;
use x_app::{Application, Journal};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        args.len() == 5,
        "expected PROFILE NEW_CHECKPOINT QUESTION FOLLOW_UP"
    );
    let app = Application::from_file(&args[1]).await?;
    let checkpoint = Path::new(&args[2]);
    let first = app.session(checkpoint, &args[3]).await?;
    let state = first.run().await?;
    ensure!(
        matches!(state.agents[&1].status, x_agent::Status::Done(_)),
        "first turn did not complete"
    );
    let next = app.follow_up(checkpoint, &args[4]).await?;
    let state = next.run().await?;
    ensure!(
        matches!(state.agents[&1].status, x_agent::Status::Done(_)),
        "second turn did not complete"
    );
    for message in Journal::reader(checkpoint)?.conversation().await? {
        println!("{}  {}", message.role, message.text);
    }
    Ok(())
}
