//! What the workers write for each other when they sleep. Each function is one atomic
//! operation, except `found`, which looks first.
//!
//! All are SeqCst. The rules need that one of two workers in a race sees the other, and
//! weaker orderings do not promise this.
use crate::sys::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

/// One worker in the rules of its sleep. Made once for each, and neither cloned nor copied.
pub(crate) struct Me {
    worker: usize,
}

impl Me {
    pub(crate) fn worker(&self) -> usize {
        self.worker
    }
}

pub(crate) struct Marks {
    /// One bit for each worker that sleeps or is about to.
    asleep: AtomicU64,
    /// The sleepers without a limit.
    deep: AtomicU64,
    /// How many sleepers have a limit.
    limited: AtomicUsize,
    /// The number plus one of the sleeper that keeps its limit, or zero.
    watcher: AtomicUsize,
    /// The number plus one of the watcher while it sleeps without a limit, because all
    /// others sleep as well.
    resting: AtomicUsize,
    /// Called for spare work and not yet successful.
    searching: AtomicU64,
}

impl Marks {
    /// No worker sleeps.
    pub(crate) fn new(workers: usize) -> (Self, Vec<Me>) {
        let marks = Self {
            asleep: AtomicU64::new(0),
            deep: AtomicU64::new(0),
            limited: AtomicUsize::new(0),
            watcher: AtomicUsize::new(0),
            resting: AtomicUsize::new(0),
            searching: AtomicU64::new(0),
        };
        (marks, (0..workers).map(|worker| Me { worker }).collect())
    }

    pub(crate) fn set_asleep(&self, me: &mut Me) {
        self.asleep.fetch_or(1 << me.worker, SeqCst);
    }
    pub(crate) fn clear_asleep(&self, me: &mut Me) {
        self.asleep.fetch_and(!(1 << me.worker), SeqCst);
    }
    /// The same for any worker. Returns whether the bit was set.
    pub(crate) fn take_asleep(&self, worker: usize) -> bool {
        self.asleep.fetch_and(!(1 << worker), SeqCst) & (1 << worker) != 0
    }
    pub(crate) fn asleep(&self) -> u64 {
        self.asleep.load(SeqCst)
    }
    pub(crate) fn are_asleep(&self, all: u64, _me: &mut Me) -> bool {
        self.asleep.load(SeqCst) == all
    }

    pub(crate) fn set_deep(&self, me: &mut Me) {
        self.deep.fetch_or(1 << me.worker, SeqCst);
    }
    pub(crate) fn clear_deep(&self, me: &mut Me) {
        self.deep.fetch_and(!(1 << me.worker), SeqCst);
    }
    pub(crate) fn deep(&self, _me: &mut Me) -> u64 {
        self.deep.load(SeqCst)
    }

    pub(crate) fn count(&self, _me: &mut Me) {
        self.limited.fetch_add(1, SeqCst);
    }
    pub(crate) fn uncount(&self, _me: &mut Me) {
        self.limited.fetch_sub(1, SeqCst);
    }
    pub(crate) fn counted(&self, _me: &mut Me) -> usize {
        self.limited.load(SeqCst)
    }
    /// Take one off if the count is still `seen`. Otherwise returns what it is.
    pub(crate) fn try_uncount(&self, seen: usize, _me: &mut Me) -> Result<usize, usize> {
        self.limited
            .compare_exchange(seen, seen - 1, SeqCst, SeqCst)
    }

    pub(crate) fn is_watched(&self, _me: &mut Me) -> bool {
        self.watcher.load(SeqCst) != 0
    }
    pub(crate) fn try_watch(&self, me: &mut Me) -> bool {
        self.watcher
            .compare_exchange(0, me.worker + 1, SeqCst, SeqCst)
            .is_ok()
    }
    pub(crate) fn end_watch(&self, _me: &mut Me) {
        self.watcher.store(0, SeqCst);
    }

    pub(crate) fn set_resting(&self, me: &mut Me) {
        self.resting.store(me.worker + 1, SeqCst);
    }
    pub(crate) fn clear_resting(&self, _me: &mut Me) {
        self.resting.store(0, SeqCst);
    }
    pub(crate) fn is_resting(&self, _me: &mut Me) -> bool {
        self.resting.load(SeqCst) != 0
    }
    pub(crate) fn take_resting(&self, _me: &mut Me) -> Option<usize> {
        self.resting.swap(0, SeqCst).checked_sub(1)
    }

    pub(crate) fn is_searched(&self) -> bool {
        self.searching.load(SeqCst) != 0
    }
    pub(crate) fn set_searching(&self, worker: usize) {
        self.searching.fetch_or(1 << worker, SeqCst);
    }
    pub(crate) fn found(&self, me: &Me) {
        if self.searching.load(SeqCst) & (1 << me.worker) != 0 {
            self.searching.fetch_and(!(1 << me.worker), SeqCst);
        }
    }

    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self) -> String {
        format!(
            "asleep {:?} searching {:?} limited {:?} deep {:?} watcher {:?} resting {:?}",
            self.asleep, self.searching, self.limited, self.deep, self.watcher, self.resting
        )
    }
}
