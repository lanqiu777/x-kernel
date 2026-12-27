//! Public API checks against an independent local HTTP listener.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use x_agent::{Checkpoint, Control, JsonFile, Message, Snapshot, Status};
use x_app::{Application, DriverHooks, Durable, Journal};

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("x-app-{name}-{}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn serve(listener: &TcpListener, answer: &str) -> Result<Value> {
    let (socket, _) = listener.accept().await?;
    let mut reader = BufReader::new(socket);
    let mut length = None;
    loop {
        let mut line = String::new();
        ensure!(
            reader.read_line(&mut line).await? > 0,
            "unexpected end of request"
        );
        if line == "\r\n" {
            break;
        }
        if let Some(len) = line.to_lowercase().strip_prefix("content-length:") {
            length = Some(len.trim().parse::<usize>()?);
        }
    }
    let mut bytes = vec![0; length.context("missing content length")?];
    reader.read_exact(&mut bytes).await?;
    let data = json!({"choices":[{"finish_reason":"stop","message":{
        "role":"assistant","content":answer,"reasoning_content":"private model field"
    }}],"usage":{"total_tokens":5}})
    .to_string();
    reader.get_mut().write_all(format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{data}",data.len()
    ).as_bytes()).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn app(port: u16) -> Result<Application> {
    let config = serde_json::from_value(json!({
        "model":{"provider":"deepseek","model":"demo","endpoint":format!("http://127.0.0.1:{port}/chat")},
        "policy":{"token_limit":15}
    }))?;
    Ok(Application::new(config)?.with_keys(String::new(), String::new()))
}

async fn visible(path: &Path) -> Result<Vec<(String, String)>> {
    Ok(Journal::reader(path)?
        .conversation()
        .await?
        .into_iter()
        .map(|msg| (msg.role, msg.text))
        .collect())
}

#[tokio::test]
async fn follow_up_survives_close_preserves_history_and_consumes_the_original_budget() -> Result<()>
{
    let dir = Temp::new("conversation")?;
    let file = dir.0.join("chat");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let application = app(listener.local_addr()?.port())?;
    let provider = tokio::spawn(async move {
        let mut requests = vec![];
        for answer in ["first", "second", "third"] {
            requests.push(serve(&listener, answer).await?);
        }
        Ok::<_, anyhow::Error>(requests)
    });
    let session = application.session(&file, "question").await?;
    assert!(
        session
            .generation()
            .context("no generation")?
            .service::<DriverHooks>()
            .is_ok()
    );
    assert!(application.resume(&file).await.is_err());
    let first = tokio::spawn(session.run()).await??;
    assert_eq!(first.agents[&1].status, Status::Done("first".into()));
    let saved = application.resume(&file).await?;
    assert!(saved.handle().is_none() && saved.generation().is_none());
    saved.close().await?;
    assert!(application.follow_up(&file, " ").await.is_err());
    assert!(app(1)?.follow_up(&file, "wrong endpoint").await.is_err());

    let next = application.follow_up(&file, "again").await?;
    assert_eq!(
        next.snapshot().agents[&1].inbox,
        [Message::User("again".into())]
    );
    next.close().await?;
    assert!(application.follow_up(&file, "duplicate").await.is_err());
    assert_eq!(visible(&file).await?.len(), 3);
    let second = application.resume(&file).await?.run().await?;
    assert_eq!(second.agents[&1].status, Status::Done("second".into()));
    let third = application.follow_up(&file, "again").await?.run().await?;
    assert_eq!(third.agents[&1].memory["tokens"], 15);
    assert_eq!(third.steps, 3);
    assert!(application.follow_up(&file, "over budget").await.is_err());
    let messages = visible(&file).await?;
    assert_eq!(
        messages
            .iter()
            .map(|(r, t)| (r.as_str(), t.as_str()))
            .collect::<Vec<_>>(),
        [
            ("user", "question"),
            ("assistant", "first"),
            ("user", "again"),
            ("assistant", "second"),
            ("user", "again"),
            ("assistant", "third")
        ]
    );
    let requests = timeout(Duration::from_secs(3), provider).await???;
    assert_eq!(
        requests[2]["messages"]
            .as_array()
            .context("messages")?
            .len(),
        5
    );
    assert_eq!(requests[2]["messages"][1]["content"], "first");
    assert_eq!(requests[2]["messages"][3]["content"], "second");
    Ok(())
}

#[tokio::test]
async fn closed_controls_do_not_keep_idle_sessions_alive_or_cross_contaminate() -> Result<()> {
    let dir = Temp::new("idle")?;
    let app = app(1)?;
    let mut sessions = Vec::new();
    for name in ["one", "two"] {
        let path = dir.0.join(name);
        let mut state = Snapshot::new(name);
        state.agents.get_mut(&1).context("root")?.status = Status::Waiting;
        Durable {
            snapshot: JsonFile(path.clone()),
            journal: Journal::open(&path, true)?,
        }
        .save(&state)
        .await?;
        sessions.push(app.resume(&path).await?);
    }
    let first = sessions.remove(0);
    let handle = first.handle().context("control")?;
    let run = tokio::spawn(first.run());
    handle.send(Control::Cancel(1)).await?;
    assert_eq!(run.await??.agents[&1].status, Status::Cancelled);
    assert!(app.follow_up(dir.0.join("one"), "restart").await.is_err());
    let second = timeout(Duration::from_secs(3), sessions.remove(0).run()).await??;
    assert_eq!(second.agents[&1].status, Status::Waiting);
    assert_eq!(second.agents[&1].task, "two");
    Ok(())
}

#[tokio::test]
async fn historical_branch_is_independent_and_contains_no_future_bytes() -> Result<()> {
    let dir = Temp::new("branch")?;
    let source = dir.0.join("source");
    let fork = dir.0.join("fork");
    let latest = dir.0.join("latest");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let application = app(listener.local_addr()?.port())?;
    let provider = tokio::spawn(async move {
        let mut requests = Vec::new();
        for answer in ["first", "private-future-answer", "alternate"] {
            requests.push(serve(&listener, answer).await?);
        }
        Ok::<_, anyhow::Error>(requests)
    });
    let initial = application
        .session(&source, "question")
        .await?
        .run()
        .await?;
    let events = Journal::reader(&source)?.trace().await?;
    let next = application
        .follow_up(&source, "private-future-input")
        .await?;
    assert!(
        application
            .fork(&source, &fork, "src", "locked", None)
            .await
            .is_err()
    );
    let second = next.run().await?;
    let journal = Journal::reader(&source)?;
    assert_eq!(journal.fork_points().await?, [1, 2]);
    assert!(journal.branch().await?.is_none());
    let original = std::fs::read(dir.0.join("source.sqlite"))?;

    let copy = application
        .fork(&source, &latest, "src", "recent", None)
        .await?;
    assert_eq!(serde_json::to_value(copy)?, serde_json::to_value(second)?);
    assert_eq!(Journal::reader(&latest)?.fork_points().await?, [1, 2]);
    assert_eq!(visible(&source).await?, visible(&latest).await?);
    assert!(
        application
            .fork(&source, &latest, "src", "no overwrite", Some(1))
            .await
            .is_err()
    );
    assert_eq!(visible(&source).await?, visible(&latest).await?);

    // Even non-public native exchanges must stop at the fork point.
    let old = application
        .fork(&latest, &fork, "latest", "另一条思路", Some(1))
        .await?;
    assert_eq!(serde_json::to_value(old)?, serde_json::to_value(initial)?);
    assert!(application.resume(&fork).await?.handle().is_none());
    assert_eq!(Journal::reader(&fork)?.trace().await?, events);
    assert_eq!(Journal::reader(&fork)?.fork_points().await?, [1]);
    assert_eq!(visible(&fork).await?.len(), 2);
    for filename in ["fork", "fork.sqlite"] {
        let raw = std::fs::read(dir.0.join(filename))?;
        assert!(!String::from_utf8_lossy(&raw).contains("private-future"));
    }
    let alternate = application
        .follow_up(&fork, "different")
        .await?
        .run()
        .await?;
    assert_eq!(
        alternate.agents[&1].status,
        Status::Done("alternate".into())
    );
    assert_eq!(alternate.agents[&1].memory["tokens"], 10);
    let branch = Journal::reader(&fork)?
        .branch()
        .await?
        .context("missing metadata")?;
    assert_eq!(branch.parent, "latest");
    assert_eq!(branch.name, "另一条思路");
    assert_eq!(branch.answer, 1);
    assert_eq!(Journal::reader(&fork)?.fork_points().await?, [1, 2]);
    assert_eq!(std::fs::read(dir.0.join("source.sqlite"))?, original);
    assert_eq!(visible(&source).await?, visible(&latest).await?);
    let requests = timeout(Duration::from_secs(3), provider).await???;
    assert_eq!(requests[2]["messages"][1]["content"], "first");
    assert!(requests[2].to_string().contains("different"));
    assert!(!requests[2].to_string().contains("private-future"));
    Ok(())
}

#[tokio::test]
async fn branch_rejects_nonterminal_and_failed_sources_and_never_overwrites() -> Result<()> {
    let dir = Temp::new("fork-errors")?;
    let source = dir.0.join("src");
    let fork = dir.0.join("dest");
    let app = app(1)?;
    let store = Durable {
        snapshot: JsonFile(source.clone()),
        journal: Journal::open(&source, true)?,
    };
    let mut state = Snapshot::new("question");
    for status in [
        Status::Ready,
        Status::Cancelled,
        Status::Failed("error".into()),
    ] {
        state.agents.get_mut(&1).context("missing root")?.status = status;
        store.save(&state).await?;
        assert!(store.journal.fork_points().await?.is_empty());
        assert!(app.fork(&source, &fork, "src", "test", None).await.is_err());
    }
    state.agents.get_mut(&1).context("missing root")?.status = Status::Done("yes".into());
    store.save(&state).await?;
    drop(store);
    for (name, answer) in [("", None), ("test", Some(0)), ("test", Some(2))] {
        assert!(app.fork(&source, &fork, "src", name, answer).await.is_err());
    }
    assert!(!fork.exists());
    assert!(!dir.0.join("dest.sqlite").exists());
    std::fs::write(&fork, "keep")?;
    assert!(app.fork(&source, &fork, "src", "test", None).await.is_err());
    assert_eq!(std::fs::read_to_string(&fork)?, "keep");
    std::fs::remove_file(&fork)?;
    // Emulate a journal predating the branching tables.
    let raw = rusqlite::Connection::open(dir.0.join("src.sqlite"))?;
    raw.execute_batch("DROP TABLE branch; DROP TABLE fork_points;")?;
    assert!(Journal::reader(&source)?.branch().await?.is_none());
    assert_eq!(Journal::reader(&source)?.fork_points().await?, [1]);
    app.fork(&source, &fork, "src", "legacy", None).await?;
    assert_eq!(visible(&source).await?, visible(&fork).await?);

    // Inject an incompatible schema after creating the source, failing mid-copy.
    raw.execute_batch("ALTER TABLE events ADD COLUMN incompatible TEXT;")?;
    let aborted = dir.0.join("aborted");
    assert!(
        app.fork(&source, &aborted, "src", "broken", None)
            .await
            .is_err()
    );
    assert!(!aborted.exists());
    assert!(!dir.0.join("aborted.sqlite").exists());
    assert!(
        !std::fs::read_dir(&dir.0)?
            .flatten()
            .any(|f| f.file_name().to_string_lossy().ends_with(".fork"))
    );
    Ok(())
}
