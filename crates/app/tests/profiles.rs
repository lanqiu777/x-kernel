//! Exercise the public API without invoking a model or changing process cwd.
mod common;
use anyhow::{Context, Result};
use common::Temp;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use x_app::{Application, Config, Session};
use x_tools::Registry;

fn profile() -> Value {
    json!({
        "model": {"protocol":"chat", "model":"local","tools":true,
                  "endpoint":"http://127.0.0.1:1/v1/chat/completions"},
        "workspace":{"files":{"guide":"notes/text"}},
        "allow":["workspace_read"]
    })
}

fn write(root: &Path, text: &str) -> Result<()> {
    fs::create_dir_all(root.join("notes"))?;
    fs::write(root.join("notes/text"), text)?;
    Ok(())
}

async fn line(session: &Session) -> Result<Value> {
    let tools = session
        .generation()
        .context("session not started")?
        .service::<Registry>()?;
    let answer = tools
        .invoke(
            "workspace_read",
            json!({"file":"guide","start":1,"end":1}),
            Duration::from_secs(1),
        )
        .await?;
    Ok(answer["lines"][0].clone())
}

#[tokio::test]
async fn shipped_team_profile_resolves_without_repository_cwd() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let app = Application::from_file(root.join("profiles/team.json")).await?;
    assert_eq!(app.config().skill_root, Some(root.join("fixtures/skills")));
    let session = app.ephemeral("team").await?;
    assert_eq!(
        line(&session).await?,
        fs::read_to_string(root.join("README.md"))?
            .lines()
            .next()
            .unwrap()
    );
    session.close().await
}

#[tokio::test]
async fn check_stays_offline_but_missing_paths_fail_before_db_creation() -> Result<()> {
    let dir = Temp::new("profile-check")?;
    let path = dir.0.join("profile.json");
    fs::write(&path, profile().to_string())?;
    assert!(Config::plan_file(&path).await.is_ok());
    let error = Application::from_file(&path)
        .await
        .err()
        .context("missing file accepted")?;
    assert!(error.to_string().contains("guide") && error.to_string().contains("text"));
    write(&dir.0, "ok")?;
    let app = Application::from_file(&path).await?;
    fs::remove_file(dir.0.join("notes/text"))?;
    assert!(app.session(dir.0.join("run"), "read").await.is_err());
    assert!(!dir.0.join("run").exists() && !dir.0.join("run.sqlite").exists());
    let mut cfg = profile();
    cfg["skills"] = json!(["unknown"]);
    cfg["skill_root"] = json!("absent-skills");
    fs::write(&path, cfg.to_string())?;
    let error = Application::from_file(path)
        .await
        .err()
        .context("missing skills accepted")?;
    assert!(error.to_string().contains("absent-skills"));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_workspaces_pin_root_and_keep_independent_snapshots() -> Result<()> {
    let dir = Temp::new("workspace-roots")?;
    let other = dir.0.join("second");
    write(&dir.0, "first")?;
    write(&other, "second")?;
    let profile_path = dir.0.join("profile.json");
    fs::write(&profile_path, profile().to_string())?;
    let app = Application::from_file(&profile_path).await?;
    let named = app.with_workspace(&other).await?;
    assert_ne!(named.workspace_fingerprint()?, app.workspace_fingerprint()?);
    assert_eq!(
        named.workspace_fingerprint()?,
        app.with_workspace(&other).await?.workspace_fingerprint()?
    );
    let named = named.with_model(
        app.config().model.clone(),
        app.config().options.clone(),
        String::new(),
    )?;
    let pinned = dir.0.join("pinned");
    fs::rename(&other, &pinned)?;
    write(&other, "replacement")?;
    let (first, second) = tokio::try_join!(app.ephemeral("first"), named.ephemeral("second"))?;
    write(&pinned, "edit")?;
    assert_eq!(line(&first).await?, "first");
    assert_eq!(line(&second).await?, "second");
    let updated = named.ephemeral("refresh").await?;
    assert_eq!(line(&updated).await?, "edit");
    first.close().await?;
    second.close().await?;
    updated.close().await
}

#[cfg(unix)]
#[tokio::test]
async fn named_workspaces_reject_escapes_and_recheck_on_mount() -> Result<()> {
    use std::os::unix::fs::symlink;
    let dir = Temp::new("workspace-escapes")?;
    let other = dir.0.join("second");
    write(&dir.0, "outside")?;
    write(&other, "inside")?;
    let app = Application::new(serde_json::from_value(profile())?)?;
    let named = app.with_workspace(&other).await?;
    fs::remove_dir_all(other.join("notes"))?;
    symlink(dir.0.join("notes"), other.join("notes"))?;
    assert!(named.ephemeral("swapped parent").await.is_err());
    assert!(app.with_workspace(&other).await.is_err());
    fs::remove_file(other.join("notes"))?;
    fs::create_dir(other.join("notes"))?;
    symlink(dir.0.join("notes/text"), other.join("notes/text"))?;
    assert!(named.ephemeral("swapped leaf").await.is_err());
    for path in [json!("../notes/text"), json!(dir.0.join("notes/text"))] {
        let mut cfg = profile();
        cfg["workspace"]["files"]["guide"] = path;
        let app = Application::new(serde_json::from_value(cfg)?)?;
        assert!(app.with_workspace(&other).await.is_err());
    }
    let mut cfg = profile();
    cfg["servers"] = json!([{"name":"server", "executable":"/never-run"}]);
    let app = Application::new(serde_json::from_value(cfg)?)?;
    let error = app
        .with_workspace(&dir.0)
        .await
        .err()
        .context("accepted MCP process")?;
    assert!(error.to_string().contains("MCP"));
    Ok(())
}
