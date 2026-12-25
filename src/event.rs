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

type Listener<T> = Arc<dyn Fn(&T) + Send + Sync>;

pub struct Event<T> {
    next: AtomicU64,
    listeners: Arc<Mutex<BTreeMap<u64, Listener<T>>>>,
}

impl<T> Default for Event<T> {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(0),
            listeners: Default::default(),
        }
    }
}

impl<T: 'static> Event<T> {
    pub fn on(&self, owner: &Scope, f: impl Fn(&T) + Send + Sync + 'static) -> Result<()> {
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

    pub fn emit(&self, value: &T) {
        let snapshot: Vec<_> = self.listeners.lock().unwrap().values().cloned().collect();
        for f in snapshot {
            f(value);
        }
    }
}
