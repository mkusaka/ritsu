//! Sleep and wake protocol of a driver owner. The Loom model compiles this
//! file with its own atomics. See docs/driver.md.
use crate::atomic::{fence, AtomicBool, AtomicU8, AtomicUsize, Ordering};

const EMPTY: u8 = 0;
const PARKED: u8 = 1;
const NOTIFIED: u8 = 2;

/// One owner sleeps and any thread wakes it. Every change is a read-modify-
/// write, so either the owner sees a notification or the notifier sees it
/// parked.
pub(crate) struct Token(AtomicU8);

impl Token {
    pub(crate) fn new() -> Self {
        Self(AtomicU8::new(EMPTY))
    }

    /// Owner only. Returns false after consuming an earlier notification. On
    /// true, wait on the queue and then call `resume`.
    pub(crate) fn prepare(&self) -> bool {
        let empty = self
            .0
            .compare_exchange(EMPTY, PARKED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if !empty {
            self.0.swap(EMPTY, Ordering::AcqRel);
        }
        empty
    }

    /// Owner only. Acquires whatever was published before a notification.
    pub(crate) fn resume(&self) {
        self.0.swap(EMPTY, Ordering::AcqRel);
    }

    /// Publish the work first. The caller must interrupt the queue on true.
    pub(crate) fn notify(&self) -> bool {
        self.0.swap(NOTIFIED, Ordering::AcqRel) == PARKED
    }

    pub(crate) fn parked(&self) -> bool {
        self.0.load(Ordering::Acquire) == PARKED
    }
}

/// Set while the watchdog sleeps without a timeout.
pub(crate) struct Rest(AtomicBool);

impl Rest {
    pub(crate) fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Watchdog only. Announce the rest, then look at the owners. Returns
    /// false if one is awake.
    pub(crate) fn begin(&self, quiet: impl FnOnce() -> bool) -> bool {
        self.0.store(true, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        let quiet = quiet();
        if !quiet {
            self.0.store(false, Ordering::SeqCst);
        }
        quiet
    }

    /// Watchdog only. Returns true if an owner ended the rest.
    pub(crate) fn end(&self) -> bool {
        !self.0.swap(false, Ordering::AcqRel)
    }

    /// Owner only, after it stopped being parked. The caller must interrupt
    /// the watchdog's queue on true.
    pub(crate) fn disturb(&self) -> bool {
        fence(Ordering::SeqCst);
        self.0.load(Ordering::SeqCst) && self.0.swap(false, Ordering::AcqRel)
    }

    #[cfg(test)]
    pub(crate) fn announced(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Number of registrations in a queue, for readers without the table lock.
///
/// Only the owner of a private queue registers there. Its own update comes
/// first in the lock order, so it never reads zero while one of its
/// registrations is live. Other threads only remove. The owner can see that
/// late, which costs a look.
pub(crate) struct Occupancy(AtomicUsize);

impl Occupancy {
    pub(crate) fn new() -> Self {
        Self(AtomicUsize::new(0))
    }

    /// Call with the table locked, after every change.
    pub(crate) fn set(&self, registered: usize) {
        self.0.store(registered, Ordering::Relaxed);
    }

    pub(crate) fn vacant(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 0
    }
}
