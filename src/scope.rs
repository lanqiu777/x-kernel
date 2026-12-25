//! Ownership of background work and reversible effects.
use anyhow::{Result, anyhow, ensure};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

type Cleanup = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send>;
type Outcome = std::result::Result<(), String>;

#[derive(Default)]
struct Resources {
    children: Vec<Scope>,
    tasks: Vec<JoinHandle<()>>,
    cleanup: Vec<Cleanup>,
}

struct Inner {
    token: CancellationToken,
    resources: Mutex<Option<Resources>>,
    done: watch::Sender<Option<Outcome>>,
    grace: Duration,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.token.cancel();
        if let Some(r) = self.resources.get_mut().unwrap().take() {
            for task in r.tasks {
                task.abort();
            }
        }
    }
}

/// Call close explicitly to join tasks and run async cleanup. Dropping the
/// last handle is only a cancellation fallback.
#[derive(Clone)]
pub struct Scope(Arc<Inner>);

impl Default for Scope {
    fn default() -> Self {
        Self::new(Duration::from_secs(5))
    }
}

impl Scope {
    pub fn new(grace: Duration) -> Self {
        Self::create(CancellationToken::new(), grace)
    }

    fn create(token: CancellationToken, grace: Duration) -> Self {
        Self(Arc::new(Inner {
            token,
            grace,
            resources: Mutex::new(Some(Resources::default())),
            done: watch::channel(None).0,
        }))
    }

    pub fn is_closed(&self) -> bool {
        self.0.token.is_cancelled()
    }

    fn register<T>(&self, f: impl FnOnce(&mut Resources) -> T) -> Result<T> {
        let mut resources = self.0.resources.lock().unwrap();
        ensure!(!self.is_closed(), "scope is closing");
        Ok(f(resources
            .as_mut()
            .ok_or_else(|| anyhow!("scope is closed"))?))
    }

    pub fn fork(&self) -> Result<Self> {
        self.register(|r| {
            let child = Self::create(self.0.token.child_token(), self.0.grace);
            r.children.retain(|c| c.0.done.borrow().is_none());
            r.children.push(child.clone());
            child
        })
    }

    /// Cooperative cancellation first. On timeout abort tasks that still yield.
    pub fn spawn<F, Fut>(&self, start: F) -> Result<()>
    where
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let token = self.0.token.child_token();
        self.register(|r| {
            r.tasks
                .push(tokio::spawn(async move { start(token).await }))
        })
    }

    pub fn defer<F, Fut>(&self, f: F) -> Result<()>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.register(|r| r.cleanup.push(Box::new(move || Box::pin(f()))))
    }

    /// All callers join the same teardown, even if the first waiter is dropped.
    /// Never await this from a task or cleanup owned by this scope.
    pub async fn close(&self) -> Result<()> {
        let mut done = self.0.done.subscribe();
        let owned = self.0.resources.lock().unwrap().take();
        if let Some(resources) = owned {
            self.0.token.cancel();
            let inner = self.0.clone();
            tokio::spawn(async move {
                let outcome = resources.drain(inner.grace).await;
                inner.done.send_replace(Some(outcome));
            });
        }
        let outcome = done.wait_for(Option::is_some).await?.clone().unwrap();
        outcome.map_err(anyhow::Error::msg)
    }
}

impl Resources {
    fn drain(self, grace: Duration) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        Box::pin(async move {
            let mut errors = Vec::new();
            for child in self.children.into_iter().rev() {
                if let Err(e) = child.close().await {
                    errors.push(e.to_string());
                }
            }
            let deadline = tokio::time::Instant::now() + grace;
            for mut job in self.tasks {
                match tokio::time::timeout_at(deadline, &mut job).await {
                    Ok(Ok(())) => (),
                    Ok(Err(e)) => errors.push(e.to_string()),
                    Err(_) => {
                        job.abort();
                        let _ = job.await;
                        errors.push("task exceeded shutdown grace".into());
                    }
                }
            }
            for cleanup in self.cleanup.into_iter().rev() {
                match tokio::spawn(async move { cleanup().await }).await {
                    Ok(Ok(())) => (),
                    Ok(Err(e)) => errors.push(format!("{e:#}")),
                    Err(e) => errors.push(e.to_string()),
                }
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors.join(" | "))
            }
        })
    }
}
