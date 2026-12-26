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
        if let Some((_, waker)) = self.update(|queue| queue.parked.pop_first()) {
            let _ = isolated(|| waker.wake());
        }
    }

    /// Call after closing admission. Everyone must observe it.
    pub(super) fn closed(&self) {
        for (_, waker) in self.update(|queue| std::mem::take(&mut queue.parked)) {
            let _ = isolated(|| waker.wake());
        }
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
            let id = *self.id.get_or_insert_with(|| {
                queue.next += 1;
                queue.next
            });
            queue.parked.insert(id, waker)
        });
        fence(Ordering::SeqCst);
        let _ = isolated(|| drop(displaced));
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let Some(id) = self.id else { return };
        match self.vacancy.update(|queue| queue.parked.remove(&id)) {
            Some(waker) => {
                let _ = isolated(|| drop(waker));
            }
            None => self.vacancy.wake_oldest(),
        }
    }
}
