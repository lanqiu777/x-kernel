#![forbid(unsafe_code)]
use anyhow::{Result, ensure};
use std::io::{self, Read};

fn main() -> Result<()> {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    io::stdin().take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT as usize, "report over 32 MiB");
    let report = x_review::summarize(&serde_json::from_slice(&bytes)?, 512)?;
    serde_json::to_writer_pretty(io::stdout().lock(), &report)?;
    Ok(())
}
