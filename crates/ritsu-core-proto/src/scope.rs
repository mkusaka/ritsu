//! A limit on the live tasks of one client. Minimal, to show what a spawn costs without
//! one: a test of a pointer, and no atomic operation.
//!
//! A task holds a place from its spawn to the destruction of its future. What it
//! spawns belongs to the same scope, on whatever worker it runs.
use crate::{
    runtime::Spawner,
    sys::sync::atomic::{AtomicUsize, Ordering::SeqCst},
    task::Handle,
};
use std::{future::Future, sync::Arc};

pub(crate) struct Limit {
    live: AtomicUsize,
    most: usize,
}

impl Limit {
    pub(crate) fn take(&self) -> bool {
        let mut live = self.live.load(SeqCst);
        while live < self.most {
            match self.live.compare_exchange(live, live + 1, SeqCst, SeqCst) {
                Ok(_) => return true,
                Err(now) => live = now,
            }
        }
        false
    }

    pub(crate) fn give_back(&self) {
        self.live.fetch_sub(1, SeqCst);
    }
}

/// Tasks that share a limit.
#[derive(Clone)]
pub struct Scope {
    spawner: Spawner,
    limit: Arc<Limit>,
}

/// The scope was full. The future comes back.
pub struct Rejected<F>(pub F);

impl Scope {
    /// At most `most` tasks at a time.
    pub fn new(spawner: Spawner, most: usize) -> Self {
        let limit = Limit {
            live: AtomicUsize::new(0),
            most,
        };
        Self {
            spawner,
            limit: Arc::new(limit),
        }
    }

    /// Start a task in this scope, or return the future if the scope is full.
    pub fn try_spawn<F>(&self, future: F) -> Result<Handle<F::Output>, Rejected<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        if !self.limit.take() {
            return Err(Rejected(future));
        }
        Ok(self.spawner.spawn_charged(future, self.limit.clone()))
    }

    /// The tasks that hold a place now.
    pub fn live(&self) -> usize {
        self.limit.live.load(SeqCst)
    }
}
