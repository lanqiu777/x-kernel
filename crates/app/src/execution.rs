//! One exclusive execution of a team. Completed sessions are inert.
use crate::{Application, Durable, Journal};
use anyhow::{Context, Result, ensure};
use std::{fs::File, path::Path};
use tokio::fs;
use x_agent::{Checkpoint, Handle, JsonFile, Runtime, Snapshot, Team};
use x_kernel::{Generation, Kernel};

pub(crate) struct Lease {
    snapshot: JsonFile,
    lock: File,
    pub has_db: bool,
}
impl Lease {
    pub async fn acquire(path: &Path) -> Result<Self> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(sidecar(path, ".lock"))
            .with_context(|| {
                format!(
                    "cannot open checkpoint lock for {}. Check the parent directory and its permissions",
                    path.display()
                )
            })?;
        lock.try_lock().context("checkpoint is already in use")?;
        let has_db = fs::try_exists(sidecar(path, ".sqlite")).await?;
        Ok(Self {
            snapshot: JsonFile(path.to_owned()),
            lock,
            has_db,
        })
    }
    pub async fn ensure_new(&self) -> Result<()> {
        ensure!(
            !self.has_db && !fs::try_exists(&self.snapshot.0).await?,
            "checkpoint exists at {}{}\nTo continue the saved task, append --resume to the same command. For a new run, choose a different checkpoint path.",
            self.snapshot.0.display(),
            if self.has_db { ".sqlite" } else { "" }
        );
        Ok(())
    }
    pub async fn restore(&self, expected: Option<&str>) -> Result<Snapshot> {
        let path = &self.snapshot.0;
        let state = if self.has_db {
            Journal::reader(path)?.load().await?
        } else {
            let raw = fs::read(path).await.with_context(|| {
                format!(
                    "cannot resume checkpoint {}. Check the path or start a new session with run",
                    path.display()
                )
            })?;
            let legacy: serde_json::Value = serde_json::from_slice(&raw)?;
            ensure!(
                legacy.get("in_flight").is_none(),
                "missing session database, restore the .sqlite sidecar"
            );
            serde_json::from_value(legacy)?
        };
        if let Some(task) = expected {
            ensure!(
                state.agents.get(&1).context("missing root")?.task == task,
                "task differs from the saved task. Use a new checkpoint path for a different task."
            );
        }
        if self.has_db {
            self.snapshot.save(&state).await?;
        }
        Ok(state)
    }
    pub fn open(self) -> Result<(Durable, File)> {
        let journal = Journal::open(&self.snapshot.0, !self.has_db)?;
        Ok((
            Durable {
                journal,
                snapshot: self.snapshot,
            },
            self.lock,
        ))
    }
}

/// Owns a private kernel and checkpoint lease until run() or close() finishes.
/// A completed resume has no active kernel or control channel.
pub struct Session(Execution);
enum Execution {
    Saved(Snapshot),
    Active(Box<Active>),
}
struct Active {
    team: Team,
    handle: Handle,
    kernel: Kernel,
    store: Box<dyn Checkpoint>,
    journal: Journal,
    _lock: Option<File>,
}

impl Session {
    pub(crate) fn finished(state: Snapshot) -> Self {
        Self(Execution::Saved(state))
    }
    pub(crate) async fn start(
        app: &Application,
        resources: crate::Resources,
        state: Snapshot,
        durable: Option<(Durable, File)>,
        previous: Option<(usize, String)>,
    ) -> Result<Self> {
        let mut kernel = Kernel::default();
        // Ephemeral application sessions also need one ledger shared by all
        // agents. Never put this on a reusable application or kernel template.
        let journal = match &durable {
            Some((store, _)) => store.journal.clone(),
            None => Journal::memory()?,
        };
        let prepare = async {
            resources
                .assemble(
                    &mut kernel,
                    app.key.to_string(),
                    app.worker_key.to_string(),
                    Some(journal.clone()),
                )
                .await?;
            let runtime = kernel
                .current()
                .context("kernel has no active generation")?
                .service::<Runtime>()?;
            let (team, handle) = runtime.team(state)?;
            if let Some(reply) = previous {
                let (store, _) = durable.as_ref().context("missing follow-up store")?;
                store.save_follow_up(team.snapshot(), reply).await?;
            }
            Ok((team, handle))
        }
        .await;
        let (team, handle) = match prepare {
            Ok(active) => active,
            Err(e) => return shutdown(kernel, Err(e)).await,
        };
        let (store, lock): (Box<dyn Checkpoint>, _) = match durable {
            Some((store, file)) => (Box::new(store), Some(file)),
            None => (Box::new(journal.clone()), None),
        };
        Ok(Self(Execution::Active(Box::new(Active {
            team,
            handle,
            kernel,
            store,
            journal,
            _lock: lock,
        }))))
    }

    /// The initial state before run(). Subscribe via the handle for live updates.
    pub fn snapshot(&self) -> &Snapshot {
        match &self.0 {
            Execution::Saved(state) => state,
            Execution::Active(a) => a.team.snapshot(),
        }
    }

    /// Clone before starting run(). Drop all handles to let an idle team return.
    pub fn handle(&self) -> Option<Handle> {
        match &self.0 {
            Execution::Saved(_) => None,
            Execution::Active(a) => Some(a.handle.clone()),
        }
    }

    /// Access typed services such as DriverHooks before dispatching a session.
    pub fn generation(&self) -> Option<&Generation> {
        match &self.0 {
            Execution::Saved(_) => None,
            Execution::Active(a) => a.kernel.current(),
        }
    }

    /// Execute once and wait for teardown. Check root status on success:
    /// a failed agent is represented in the snapshot as Status::Failed.
    pub async fn run(self) -> Result<Snapshot> {
        match self.0 {
            Execution::Saved(state) => Ok(state),
            Execution::Active(active) => {
                let Active {
                    team,
                    handle,
                    kernel,
                    store,
                    journal,
                    _lock,
                } = *active;
                // Never keep a sender alive on behalf of a disconnected caller.
                drop(handle);
                log::info!(target: "x_kernel", "session.started");
                let run = journal.run();
                let outcome = team.run(store.as_ref()).await;
                let error = match &outcome {
                    Err(_) => Some("runtime"),
                    Ok(snapshot) => match &snapshot.agents[&1].status {
                        x_agent::Status::Failed(_) => Some("failed"),
                        x_agent::Status::Cancelled => Some("cancelled"),
                        _ => None,
                    },
                };
                run.finish_workflow(error);
                log::info!(target: "x_kernel", "session.stopped");
                shutdown(kernel, outcome).await
            }
        }
    }

    /// Explicitly close a prepared session without running a step.
    pub async fn close(self) -> Result<()> {
        if let Execution::Active(mut active) = self.0 {
            active.kernel.shutdown().await?;
        }
        Ok(())
    }
}

async fn shutdown<T>(mut kernel: Kernel, outcome: Result<T>) -> Result<T> {
    match (outcome, kernel.shutdown().await) {
        (result, Ok(())) => result,
        (Ok(_), Err(cleanup)) => Err(cleanup),
        (Err(error), Err(cleanup)) => {
            Err(error.context(format!("kernel shutdown also failed: {cleanup:#}")))
        }
    }
}

pub(crate) fn sidecar(path: &Path, suffix: &str) -> std::ffi::OsString {
    let mut file = path.as_os_str().to_owned();
    file.push(suffix);
    file
}
