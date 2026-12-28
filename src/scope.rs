//! Ownership of background work and reversible effects.
use crate::{Event, Registry};
use anyhow::{Result, anyhow, ensure};
use std::{
    any::{TypeId, type_name},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

type Cleanup = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send>;
type Outcome = std::result::Result<(), String>;

#[derive(Default)]
struct Resources {
    local: Registry,
    inherited: Registry,
    events: Registry,
    children: Vec<Scope>,
    tasks: Vec<JoinHandle<()>>,
    cleanup: Vec<Cleanup>,
}

struct Inner {
    parent: Weak<Inner>,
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
    /// Create a root. Its tasks share one shutdown grace period after children
    /// close. Each child inherits the duration and receives its own deadline.
    pub fn new(grace: Duration) -> Self {
        Self::create(None, grace, Registry::new())
    }

    fn create(parent: Option<&Self>, grace: Duration, inherited: Registry) -> Self {
        Self(Arc::new(Inner {
            token: parent.map(|s| s.0.token.child_token()).unwrap_or_default(),
            parent: parent.map(|s| Arc::downgrade(&s.0)).unwrap_or_default(),
            grace,
            resources: Mutex::new(Some(Resources {
                inherited,
                ..Resources::default()
            })),
            done: watch::channel(None).0,
        }))
    }

    pub(crate) fn with_services(services: Registry) -> Self {
        Self::create(None, Duration::from_secs(5), services)
    }

    pub(crate) fn same_owner(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Report cancellation, including during cleanup. Await [`Self::close`]
    /// to observe completion and any errors.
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

    /// Attach a child that inherits cancellation and can shadow local services.
    pub fn fork(&self) -> Result<Self> {
        self.fork_with(Registry::new())
    }

    pub(crate) fn fork_with(&self, inherited: Registry) -> Result<Self> {
        self.register(|r| {
            let child = Self::create(Some(self), self.0.grace, inherited);
            r.children.retain(|c| c.0.done.borrow().is_none());
            r.children.push(child.clone());
            child
        })
    }

    /// Bind a local service. A child may shadow an inherited value, but a
    /// duplicate local binding fails. Closing the scope releases its bindings.
    pub fn provide<T: Send + Sync + 'static>(&self, value: T) -> Result<()> {
        self.bind(Arc::new(value))
    }

    pub(crate) fn bind<T: Send + Sync + 'static>(&self, value: Arc<T>) -> Result<()> {
        // Borrow the handle so rejected values drop outside the resources lock.
        self.register(|r| {
            let id = TypeId::of::<T>();
            ensure!(
                !r.local.contains_key(&id),
                "duplicate local service {}",
                type_name::<T>()
            );
            r.local.insert(id, value.clone());
            Ok(())
        })?
    }

    fn ancestors(&self) -> impl Iterator<Item = Self> {
        std::iter::successors(Some(self.clone()), |s| s.0.parent.upgrade().map(Self))
    }

    /// Resolve nearest binding first. Ancestor registrations are live, while
    /// a generation fork pins the generation it was created from.
    pub fn service<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        let id = TypeId::of::<T>();
        for scope in self.ancestors() {
            if let Some(service) =
                scope.register(|r| r.local.get(&id).or_else(|| r.inherited.get(&id)).cloned())?
            {
                return service
                    .downcast()
                    .map_err(|_| anyhow!("invalid service {}", type_name::<T>()));
            }
        }
        Err(anyhow!("unavailable service {}", type_name::<T>()))
    }

    /// Observe notifications originating here or in descendants.
    pub fn on<T: 'static>(&self, listener: impl Fn(&T) + Send + Sync + 'static) -> Result<()> {
        let event = self.register(|r| {
            r.events
                .entry(TypeId::of::<T>())
                .or_insert_with(|| Arc::new(Event::<T>::default()))
                .clone()
        })?;
        event
            .downcast::<Event<T>>()
            .map_err(|_| anyhow!("invalid event type"))?
            .on(self, listener)
    }

    /// Dispatch locally, then upwards. No callback runs with a scope lock held.
    pub fn emit<T: 'static>(&self, value: &T) -> Result<()> {
        for scope in self.ancestors() {
            if let Some(event) = scope.register(|r| r.events.get(&TypeId::of::<T>()).cloned())? {
                event
                    .downcast::<Event<T>>()
                    .map_err(|_| anyhow!("invalid event type"))?
                    .emit(value);
            }
        }
        Ok(())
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

    /// Schedule asynchronous cleanup after tasks finish. Actions run once
    /// in reverse registration order, including after an earlier error.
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
