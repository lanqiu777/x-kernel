//! Typed, synchronous, ordered notifications. Dispatch uses a snapshot.
use crate::Scope;
use anyhow::Result;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

type Listener<T, R> = Arc<dyn Fn(&T) -> R + Send + Sync>;

/// A notification hook whose listeners return no value.
pub type Event<T> = Hook<T, ()>;

/// Typed callbacks invoked from a registration-ordered snapshot. Changes to
/// subscriptions affect future dispatches, including nested dispatches.
pub struct Hook<T, R> {
    next: AtomicU64,
    listeners: Arc<Mutex<BTreeMap<u64, Listener<T, R>>>>,
}

impl<T, R> Default for Hook<T, R> {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(0),
            listeners: Default::default(),
        }
    }
}

impl<T: 'static, R: 'static> Hook<T, R> {
    /// Register a callback until its owning scope runs cleanup.
    pub fn on(&self, owner: &Scope, f: impl Fn(&T) -> R + Send + Sync + 'static) -> Result<()> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let weak = Arc::downgrade(&self.listeners);
        let mut listeners = self.listeners.lock().unwrap();
        owner.defer(move || async move {
            if let Some(bus) = weak.upgrade() {
                let removed = bus.lock().unwrap().remove(&id);
                drop(removed);
            }
            Ok(())
        })?;
        listeners.insert(id, Arc::new(f));
        Ok(())
    }

    fn snapshot(&self) -> Vec<Listener<T, R>> {
        self.listeners.lock().unwrap().values().cloned().collect()
    }

    /// Call each listener synchronously and collect all results in order.
    pub fn serial(&self, value: &T) -> Vec<R> {
        self.snapshot().into_iter().map(|f| f(value)).collect()
    }

    /// A parallel dispatch returns results in registration order.
    pub async fn parallel(&self, value: Arc<T>) -> Result<Vec<R>>
    where
        T: Send + Sync,
        R: Send,
    {
        let mut running = Vec::new();
        for f in self.snapshot() {
            let input = value.clone();
            running.push(tokio::task::spawn_blocking(move || f(&input)));
        }
        let mut out = Vec::new();
        for job in running {
            out.push(job.await?);
        }
        Ok(out)
    }
}

impl<T: 'static> Event<T> {
    /// Notify each listener synchronously in registration order.
    pub fn emit(&self, value: &T) {
        for f in self.snapshot() {
            f(value);
        }
    }
}
impl<T: 'static, R: 'static> Hook<T, Option<R>> {
    /// Stop at the first listener returning [`Some`].
    pub fn first(&self, value: &T) -> Option<R> {
        self.snapshot().iter().find_map(|f| f(value))
    }
}
impl<T: 'static> Hook<T, Result<()>> {
    /// Require every callback to succeed, stopping at the first error.
    pub fn check(&self, value: &T) -> Result<()> {
        for f in self.snapshot() {
            f(value)?;
        }
        Ok(())
    }
}
impl<T: 'static> Hook<T, Result<T>> {
    /// Feed each result to the next listener, stopping at the first error.
    pub fn transform(&self, value: T) -> Result<T> {
        self.snapshot()
            .into_iter()
            .try_fold(value, |current, f| f(&current))
    }
}
