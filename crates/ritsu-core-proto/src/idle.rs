//! Which workers sleep, and which ones were called to look for work.
//!
//! A bit only says whom to wake. That no wake is lost follows from the order of
//! two steps on each side, with the lock of a queue in between:
//!
//! | A worker that goes to sleep | A thread that queues a task |
//! | --- | --- |
//! | sets its bit | adds the task under the lock |
//! | looks into the queue under the lock | reads the bit |
//!
//! Whoever has the lock second sees what the other did before it.
use crate::sys::sync::atomic::{AtomicU64, Ordering::SeqCst};

/// One bit for each worker.
pub(crate) const MOST: usize = 64;

pub(crate) struct Idle {
    all: u64,
    asleep: AtomicU64,
    /// Called for spare work and not yet successful. While one searches, no other
    /// is called.
    searching: AtomicU64,
}

impl Idle {
    pub(crate) fn new(workers: usize) -> Self {
        assert!((1..=MOST).contains(&workers), "1 to {MOST} workers");
        Self {
            all: u64::MAX >> (MOST - workers),
            asleep: AtomicU64::new(0),
            searching: AtomicU64::new(0),
        }
    }

    pub(crate) fn enter(&self, worker: usize) {
        self.asleep.fetch_or(1 << worker, SeqCst);
        self.found(worker);
    }

    /// Returns whether the caller took the bit, and with it the duty to wake.
    pub(crate) fn leave(&self, worker: usize) -> bool {
        self.asleep.fetch_and(!(1 << worker), SeqCst) & (1 << worker) != 0
    }

    pub(crate) fn is_asleep(&self, worker: usize) -> bool {
        self.asleep.load(SeqCst) & (1 << worker) != 0
    }

    pub(crate) fn all_asleep(&self) -> bool {
        self.asleep.load(SeqCst) == self.all
    }

    /// Choose a sleeper to look for spare work. The caller has to wake it.
    pub(crate) fn call(&self) -> Option<usize> {
        if self.searching.load(SeqCst) != 0 {
            return None;
        }
        loop {
            let asleep = self.asleep.load(SeqCst);
            if asleep == 0 {
                return None;
            }
            let worker = asleep.trailing_zeros() as usize;
            if self.leave(worker) {
                self.searching.fetch_or(1 << worker, SeqCst);
                return Some(worker);
            }
        }
    }

    /// The worker found work, or gives up and sleeps.
    pub(crate) fn found(&self, worker: usize) {
        if self.searching.load(SeqCst) & (1 << worker) != 0 {
            self.searching.fetch_and(!(1 << worker), SeqCst);
        }
    }

    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self) -> String {
        format!("asleep {:?} searching {:?}", self.asleep, self.searching)
    }
}
