//! The timers of a runtime. Each worker keeps those that it added, and threads outside share
//! one store. So workers meet at a lock only if a task moved, or if one of them fires the timers
//! of another. One lock for all would be busy all the time with 24 workers, see the
//! measurement in `docs/task-core-prototype.md`.
//!
//! **Whoever waits for events reads the first deadline of each store without a
//! lock.** That deadline is written under the lock and before the driver looks for the waiter, so
//! one of the two sees the other.
use crate::sys::{
    self,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Mutex,
    },
};
use std::{
    collections::BTreeMap,
    task::Waker,
    time::{Duration, Instant},
};

/// No timer. Later than any other deadline.
const NEVER: u64 = u64::MAX;

#[path = "timers/queue.rs"]
mod queue;
use queue::Waiting;

type Key = (Instant, u64);

// Verus models these two standard library cursors with keys and remove.
fn head<W>(map: &BTreeMap<Key, W>) -> Option<Key> {
    map.first_key_value().map(|(key, _)| *key)
}

fn first_entry<W>(
    map: &mut BTreeMap<Key, W>,
) -> Option<std::collections::btree_map::OccupiedEntry<'_, Key, W>> {
    map.first_entry()
}

#[repr(align(128))]
struct Store<U> {
    /// The first deadline in nanoseconds after the start. Written under the lock.
    first: AtomicU64,
    waiting: Mutex<Waiting<U, Waker>>,
}

/// `U` stands for a place in the count of what needs the event queue.
///
/// **That count is never zero while a deadline can be seen, and falls again.** A store takes a
/// `U` before its first deadline appears. It gives it back after the last one is gone, and then
/// the caller has to end it. A thread that adds a timer in between takes another `U`.
pub(crate) struct Timers<U> {
    begin: Instant,
    stores: Box<[Store<U>]>,
}

/// The name of a timer.
#[derive(Clone, Copy)]
pub(crate) struct Alarm {
    key: Key,
    store: usize,
}

impl<U> Timers<U> {
    pub(crate) fn new(workers: usize) -> Self {
        let store = |_| Store {
            first: AtomicU64::new(NEVER),
            waiting: Mutex::new(Waiting::new()),
        };
        Self {
            begin: sys::time::now(),
            stores: (0..=workers).map(store).collect(),
        }
    }

    fn after_begin(&self, time: Instant) -> u64 {
        let nanos = time.saturating_duration_since(self.begin).as_nanos();
        u64::try_from(nanos).unwrap_or(NEVER - 1).min(NEVER - 1)
    }

    /// Always under the store lock, before returning its last count.
    fn publish(&self, store: &Store<U>, due: Option<Instant>) {
        let first = due.map_or(NEVER, |time| self.after_begin(time));
        if first != store.first.load(SeqCst) {
            store.first.store(first, SeqCst);
        }
    }

    /// Returns whether this is the first one of its store. `take` runs under the lock, and only
    /// if the store was empty.
    pub(crate) fn add(
        &self,
        current: Option<usize>,
        due: Instant,
        waker: Waker,
        take: impl FnOnce() -> U,
    ) -> (Alarm, bool) {
        let index = match current {
            Some(worker) => worker,
            None => self.stores.len() - 1,
        };
        let store = &self.stores[index];
        let mut waiting = store.waiting.lock().unwrap();
        let (key, is_first) = waiting.add(due, waker, take, |first| self.publish(store, first));
        (Alarm { key, store: index }, is_first)
    }

    /// Replace the waker. Returns false if the timer has fired.
    pub(crate) fn renew(&self, alarm: Alarm, waker: &Waker) -> bool {
        let store = &self.stores[alarm.store];
        match store.waiting.lock().unwrap().timers.get(&alarm.key) {
            None => return false,
            Some(present) if present.will_wake(waker) => return true,
            Some(_) => {}
        }
        // A copy of a waker is code of a user, like its destructor. So neither runs under the lock,
        // which every worker needs that delivers.
        let mut new = waker.clone();
        let mut waiting = store.waiting.lock().unwrap();
        let is_there = waiting.renew(alarm.key, &mut new);
        drop(waiting);
        drop(new);
        is_there
    }

    #[must_use = "it stays in the count"]
    pub(crate) fn cancel(&self, alarm: Alarm) -> Option<U> {
        let store = &self.stores[alarm.store];
        let mut waiting = store.waiting.lock().unwrap();
        let (removed, one) = waiting.cancel(alarm.key, |first| self.publish(store, first));
        drop(waiting);
        // The waker is code of a user.
        drop(removed);
        one
    }

    /// The first deadline of all.
    pub(crate) fn first(&self) -> Option<Instant> {
        let firsts = self.stores.iter().map(|store| store.first.load(SeqCst));
        let first = firsts.min().filter(|&first| first != NEVER)?;
        self.begin.checked_add(Duration::from_nanos(first))
    }

    /// Take the wakers of all timers that are due. Reads the clock if there is a timer. Each
    /// store that is empty then gives its place to `end`.
    pub(crate) fn take_due(&self, wakers: &mut Vec<Waker>, mut end: impl FnMut(U)) {
        let mut now = None;
        for store in &self.stores {
            let first = store.first.load(SeqCst);
            if first == NEVER {
                continue;
            }
            let now = *now.get_or_insert_with(sys::time::now);
            if first > self.after_begin(now) {
                continue;
            }
            let mut waiting = store.waiting.lock().unwrap();
            let one = waiting.fire(now, wakers, |first| self.publish(store, first));
            drop(waiting);
            one.map(&mut end);
        }
    }

    /// How many wait. Takes every lock.
    pub(crate) fn len(&self) -> usize {
        let count = |store: &Store<U>| store.waiting.lock().unwrap().timers.len();
        self.stores.iter().map(count).sum()
    }

    /// At the end of the runtime. The count stays, because nobody reads it any more.
    pub(crate) fn take_all(&self, wakers: &mut Vec<Waker>) {
        for store in &self.stores {
            let mut waiting = store.waiting.lock().unwrap();
            wakers.extend(std::mem::take(&mut waiting.timers).into_values());
        }
    }
}
