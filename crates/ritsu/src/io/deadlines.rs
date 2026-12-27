//! Timers of one driver owner. The owner registers and fires them, and sleeps
//! until the earliest one. docs/time.md has the design.
use super::{retire_wakers, Key, Pending};
use crate::{blocking::isolated, io::parker::Occupancy};
use std::{sync::Mutex, task::Waker, time::Instant};

/// Only the owner adds entries, so it knows its next deadline before it
/// sleeps. Any thread can remove one. That only postpones the next deadline,
/// and an owner that sleeps until the old one wakes up early once.
pub(in crate::io) struct Store {
    pending: Mutex<Pending>,
    // Written under the lock. The owner reads it without.
    count: Occupancy,
}

impl Store {
    pub(in crate::io) fn new() -> Self {
        Self {
            pending: Mutex::default(),
            count: Occupancy::new(),
        }
    }

    /// Whether there is nothing to fire. Exact for the owner, except that it
    /// can miss that another thread removed the last timer.
    pub(in crate::io) fn vacant(&self) -> bool {
        self.count.vacant()
    }

    /// The earliest deadline.
    pub(in crate::io) fn next(&self) -> Option<Instant> {
        if self.vacant() {
            return None;
        }
        self.pending.lock().unwrap().next()
    }

    /// Owner only. Register or refresh a deadline. None means that it has
    /// expired.
    pub(super) fn enroll(&self, key: Option<Key>, due: Instant, waker: &Waker) -> Option<Key> {
        if key.is_some_and(|key| self.pending.lock().unwrap().holds(key, waker)) {
            return key;
        }
        let next = waker.clone();
        let mut pending = self.pending.lock().unwrap();
        let Some(key) = pending.identify(key, due) else {
            drop(pending);
            panic!("timer identity exhausted");
        };
        let (expired, old, unused) = pending.place(key, next);
        self.count.set(pending.queue.len());
        drop(pending);
        retire_wakers(old, unused);
        (!expired).then_some(key)
    }

    pub(super) fn withdraw(&self, key: Key) -> Option<Waker> {
        let mut pending = self.pending.lock().unwrap();
        let old = pending.withdraw(key);
        self.count.set(pending.queue.len());
        old
    }

    /// Wake everything due at `now`, in order. The lock is free during each
    /// wakeup, so a timer can still be cancelled before its turn. The owner
    /// and the watchdog can do this at the same time. Each timer goes to one
    /// of them.
    pub(in crate::io) fn expire(&self, now: Instant) {
        while !self.vacant() {
            let wake = {
                let mut pending = self.pending.lock().unwrap();
                let wake = pending.check(now).1;
                self.count.set(pending.queue.len());
                wake
            };
            let Some(wake) = wake else {
                return;
            };
            let _ = isolated(|| wake.wake());
        }
    }

    /// Wake everything. The next poll of each timer registers it elsewhere.
    /// Call after the owner stopped registering here.
    pub(in crate::io) fn evict(&self) {
        let queue = {
            let mut pending = self.pending.lock().unwrap();
            self.count.set(0);
            std::mem::take(&mut pending.queue)
        };
        for wake in queue.into_values() {
            let _ = isolated(|| wake.wake());
        }
    }

    #[cfg(test)]
    pub(in crate::io) fn len(&self) -> usize {
        self.pending.lock().unwrap().queue.len()
    }
}
