//! Tasks waiting for admission capacity, either anywhere in one runtime or
//! on one worker. The runtime has one queue for the former and one per worker
//! for the latter. Each queue is woken only for slots that all of its waiters
//! can use, so one wakeup per slot is enough and may be passed on blindly.
//!
//! A releaser publishes its free slot, fences, then checks for waiters. A
//! waiter registers, fences, then scans for a slot. At least one of the two
//! sees the other, so a slot cannot stay free next to a sleeping waiter.
//!
//! Being woken grants no slot. A woken waiter registers again before it
//! scans, under its original ticket, so a failed attempt keeps its place. A
//! waiter that leaves after being woken passes the wakeup on, because it may
//! have been the only one told about a slot.
//!
//! The parent module supplies the synchronization types. The Loom model
//! compiles this file with its own.
use super::{fence, isolated, Arc, AtomicUsize, Mutex, Ordering};
use std::{collections::BTreeMap, task::Waker};

#[path = "vacancy_map.rs"]
mod vacancy_map;

#[derive(Default)]
pub(super) struct Vacancy {
    // Length of parked. Lets a release skip the lock when nobody waits.
    waiting: AtomicUsize,
    queue: Mutex<Queue>,
}

// Tickets ascend, so the first entry is the oldest waiter. A ticket absent
// from the map while its waiter exists has been woken.
#[derive(Default)]
struct Queue {
    next: u64,
    parked: BTreeMap<u64, Waker>,
}

impl Vacancy {
    fn update<T>(&self, change: impl FnOnce(&mut Queue) -> T) -> T {
        let mut queue = self.queue.lock().unwrap();
        let result = change(&mut queue);
        self.waiting.store(queue.parked.len(), Ordering::Relaxed);
        result
    }

    /// Call after making a slot available and outside every scheduler lock.
    /// This can run a waker supplied by the user.
    #[allow(
        dead_code,
        reason = "the fixed-runtime checks call this synchronous release"
    )]
    pub(super) fn released(&self) {
        fence(Ordering::SeqCst);
        if self.waiting.load(Ordering::Relaxed) != 0 {
            self.wake_oldest();
        }
    }

    /// Offer the slot to a second queue. The fence of the preceding
    /// [`Self::released`] also orders this check after its publication.
    pub(super) fn offered(&self) {
        if self.waiting.load(Ordering::Relaxed) != 0 {
            self.wake_oldest();
        }
    }

    fn wake_oldest(&self) {
        let (first, limit) = self.update(|queue| (queue.parked.pop_first(), queue.next));
        let Some((id, waker)) = first else { return };
        if isolated(|| waker.wake()).is_err() {
            self.retry_release(id, limit);
        }
    }

    // A failed callback may synchronously register the same ticket again
    // or add new ones. Walk only later tickets from this release's cohort
    // and stop as soon as one callback returns normally.
    #[cold]
    fn retry_release(&self, mut failed: u64, limit: u64) {
        while failed < limit {
            let next = self.update(|queue| {
                let (&id, _) = queue.parked.range(failed + 1..=limit).next()?;
                Some((id, queue.parked.remove(&id).unwrap()))
            });
            let Some((id, waker)) = next else { return };
            if isolated(|| waker.wake()).is_ok() {
                return;
            }
            failed = id;
        }
    }

    /// Whether nobody waits. Exact for those who registered before the last
    /// lock of every inbox by the caller.
    pub(super) fn is_empty(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) == 0
    }

    /// Call after closing admission. Everyone must observe it.
    #[allow(
        dead_code,
        reason = "the fixed-runtime checks call this synchronous close"
    )]
    pub(super) fn closed(&self) {
        for (_, waker) in self.update(|queue| vacancy_map::detach(&mut queue.parked)) {
            let _ = isolated(|| waker.wake());
        }
    }

    #[allow(dead_code, reason = "the fixed-runtime models call closed directly")]
    pub(super) fn closed_wakers(&self) -> impl Iterator<Item = Waker> {
        self.update(|queue| vacancy_map::detach(&mut queue.parked))
            .into_values()
    }
}

/// One waiter's place in line. Dropping it leaves the line.
pub(super) struct Ticket {
    vacancy: Arc<Vacancy>,
    id: Option<u64>,
}

impl Ticket {
    pub(super) fn new(vacancy: Arc<Vacancy>) -> Self {
        Self { vacancy, id: None }
    }

    /// Register before every scan for a slot, including after a wakeup.
    pub(super) fn register(&mut self, waker: Waker) {
        let displaced = self.vacancy.update(|queue| {
            vacancy_map::register(&mut queue.parked, &mut queue.next, &mut self.id, waker)
        });
        fence(Ordering::SeqCst);
        let _ = isolated(|| drop(displaced));
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let Some(id) = self.id else { return };
        let (retired, forward) = self
            .vacancy
            .update(|queue| vacancy_map::remove(&mut queue.parked, id));
        if forward {
            self.vacancy.wake_oldest();
        } else {
            let _ = isolated(|| drop(retired));
        }
    }
}
