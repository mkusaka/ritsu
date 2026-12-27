//! Operations that complete only on request.
use crate::channel::oneshot::{channel, Receiver, Sender};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

/// Identifies one prepared operation, unique within the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id(u64);

/// The outcome of a simulated operation.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion<T> {
    /// The buffer given to [`Driver::prepare`].
    pub buffer: T,
    /// Whether cancellation was requested before completion.
    pub cancelled: bool,
}

struct Entry<T> {
    buffer: T,
    reply: Sender<Completion<T>>,
    submitted: bool,
    cancelled: bool,
}

/// Simulates completion I/O, where a submitted operation owns its buffer until
/// it completes. Dropping the driver closes all outstanding receivers.
pub struct Driver<T>(BTreeMap<Id, Entry<T>>);
impl<T> Default for Driver<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Driver<T> {
    /// Register an operation that is not submitted yet. Dropping the receiver does
    /// not cancel it.
    pub fn prepare(&mut self, buffer: T) -> (Id, Receiver<Completion<T>>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = Id(NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("operation ID exhausted"));
        let (reply, rx) = channel();
        self.0.insert(
            id,
            Entry {
                buffer,
                reply,
                submitted: false,
                cancelled: false,
            },
        );
        (id, rx)
    }
    /// Mark an operation as in progress. Returns false if it is unknown or already
    /// submitted.
    pub fn submit(&mut self, id: Id) -> bool {
        let Some(entry) = self.0.get_mut(&id) else {
            return false;
        };
        !std::mem::replace(&mut entry.submitted, true)
    }
    /// Request cancellation. An operation that is not submitted completes at once.
    /// A submitted one keeps its buffer until [`Driver::complete`]. Returns false if
    /// it is unknown or already cancelled.
    pub fn cancel(&mut self, id: Id) -> bool {
        let Some(entry) = self.0.get_mut(&id) else {
            return false;
        };
        if std::mem::replace(&mut entry.cancelled, true) {
            return false;
        }
        if !entry.submitted {
            self.finish(id);
        }
        true
    }
    /// Finish a submitted operation and return its buffer to the receiver. Returns
    /// false if it is unknown or not submitted.
    pub fn complete(&mut self, id: Id) -> bool {
        if !self.0.get(&id).is_some_and(|e| e.submitted) {
            return false;
        }
        self.finish(id);
        true
    }
    fn finish(&mut self, id: Id) {
        let entry = self.0.remove(&id).unwrap();
        let _ = entry.reply.send(Completion {
            buffer: entry.buffer,
            cancelled: entry.cancelled,
        });
    }
}
