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
        self,
        atomic::{AtomicU64, Ordering::SeqCst},
        Mutex,
    },
};
use std::{
    collections::BTreeMap,
    task::Waker,
    time::{Duration, Instant},
};

#[path = "timers/deadline.rs"]
pub(crate) mod deadline;
use deadline::NEVER;

#[path = "timers/detach.rs"]
mod detach;
#[path = "timers/queue.rs"]
mod queue;
use queue::Waiting;

type Key = (Instant, u64);

/// Per store so a full prefix cannot starve the next store under the lookout gate.
pub(crate) const GATE_BATCH: usize = 32;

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

impl<U> Store<U> {
    #[inline(always)]
    #[track_caller]
    fn lock(&self) -> sync::MutexGuard<'_, Waiting<U, Waker>> {
        // The standalone Loom tests compile this store with their own mutex.
        #[cfg(all(feature = "runtime-debug", not(test), not(ritsu_model)))]
        return crate::debug::locks::lock(
            &self.waiting,
            crate::debug::locks::Class::TimerStore,
            false,
            || {},
        );
        #[cfg(not(all(feature = "runtime-debug", not(test), not(ritsu_model))))]
        self.waiting.lock().unwrap()
    }

    fn read_first(&self) -> u64 {
        self.first.load(SeqCst)
    }
}

/// Only the holder of the store lock publishes a deadline.
struct Publication<'a> {
    begin: Instant,
    slot: &'a AtomicU64,
}

impl Publication<'_> {
    fn read(&self) -> u64 {
        self.slot.load(SeqCst)
    }

    fn write(&mut self, value: u64) {
        self.slot.store(value, SeqCst);
    }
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

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn the_one_nanosecond_minimum_is_published_and_withdrawn() {
    let timers = Timers::new(1);
    let first = timers.begin + Duration::from_nanos(1);
    let next = timers.begin + Duration::from_secs(1);
    let (later, _) = timers.add(Some(0), next, Waker::noop().clone(), || ());
    let (earlier, _) = timers.add(Some(0), first, Waker::noop().clone(), || ());
    assert_eq!(timers.first(), Some(first));
    assert_eq!(
        timers.cancel(earlier),
        None,
        "the store still owes the later timer"
    );
    assert_eq!(timers.first(), Some(next));
    assert_eq!(timers.cancel(later), Some(()));
    assert_eq!(timers.first(), None);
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

    fn publication<'a>(&self, store: &'a Store<U>) -> Publication<'a> {
        Publication {
            begin: self.begin,
            slot: &store.first,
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
        let mut waiting = store.lock();
        let (key, is_first) = waiting.add(due, waker, take, &mut self.publication(store));
        (Alarm { key, store: index }, is_first)
    }

    /// Replace the waker. Returns false if the timer has fired.
    pub(crate) fn renew(&self, alarm: Alarm, waker: &Waker) -> bool {
        let store = &self.stores[alarm.store];
        let same = |present: &Waker| present.will_wake(waker);
        match store.lock().observer(alarm.key, same) {
            None => return false,
            Some(true) => return true,
            Some(false) => {}
        }
        // A copy of a waker is code of a user, like its destructor. So neither runs under the lock,
        // which every worker needs that delivers.
        let mut new = waker.clone();
        let mut waiting = store.lock();
        let is_there = waiting.renew(alarm.key, &mut new);
        drop(waiting);
        // Preserve the original unwind, but let a normal poll observe the panic.
        if std::thread::panicking() {
            crate::task::discard(new);
        } else {
            drop(new);
        }
        is_there
    }

    #[must_use = "it stays in the count"]
    pub(crate) fn cancel(&self, alarm: Alarm) -> Option<U> {
        let store = &self.stores[alarm.store];
        // A live key cannot precede its store's published minimum. Ties still need the lock.
        #[cfg(feature = "replacement-candidate")]
        if store.read_first() > deadline::encode(self.begin, Some(alarm.key.0)) {
            return None;
        }
        let mut waiting = store.lock();
        let (removed, one) = waiting.cancel(alarm.key, &mut self.publication(store));
        drop(waiting);
        // The waker is code of a user.
        crate::task::discard(removed);
        one
    }

    #[cfg(all(test, not(ritsu_model), not(target_os = "linux")))]
    pub(crate) fn scan_part(&self, range: std::ops::Range<usize>) -> Option<Instant> {
        deadline::first(self.begin, &self.stores[range])
    }

    /// The first deadline of all.
    pub(crate) fn first(&self) -> Option<Instant> {
        deadline::first(self.begin, &self.stores)
    }

    /// Take the wakers of all timers that are due. Reads the clock if there is a timer. Each
    /// store that is empty then gives its place to `end`.
    pub(crate) fn take_due(&self, wakers: &mut Vec<Waker>, end: impl FnMut(U)) {
        self.take(wakers, end, false);
    }

    pub(crate) fn take_batch(&self, wakers: &mut Vec<Waker>, end: impl FnMut(U)) {
        self.take(wakers, end, true);
    }

    fn take(&self, wakers: &mut Vec<Waker>, mut end: impl FnMut(U), gated: bool) {
        let mut now = None;
        for store in &self.stores {
            let first = store.read_first();
            if first == NEVER {
                continue;
            }
            let now = *now.get_or_insert_with(sys::time::now);
            if !deadline::possibly_due(self.begin, first, now) {
                continue;
            }
            let mut waiting = store.lock();
            let one = if gated {
                let one =
                    waiting.fire_prefix(now, wakers, &mut self.publication(store), GATE_BATCH);
                drop(waiting);
                one
            } else {
                detach::detach(waiting, now, wakers, &mut self.publication(store))
            };
            one.map(&mut end);
        }
    }

    /// How many wait. Takes every lock.
    pub(crate) fn len(&self) -> usize {
        let count = |store: &Store<U>| store.lock().timers.len();
        self.stores.iter().map(count).sum()
    }

    /// At the end of the runtime. The count stays, because nobody reads it any more.
    pub(crate) fn take_all(&self, wakers: &mut Vec<Waker>) {
        for store in &self.stores {
            let mut waiting = store.lock();
            wakers.extend(std::mem::take(&mut waiting.timers).into_values());
        }
    }
}
