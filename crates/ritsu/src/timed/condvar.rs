//! The Loom model in loom/tests/timed.rs compiles this file with its own
//! primitives and an alert of its own.
use super::{Alert, AtomicBool, Condvar, LockResult, Mutex, MutexGuard, OnceLock, Ordering};
use std::time::Duration;

/// A condition variable for one waiting thread at a time.
///
/// As usual, change the condition under the mutex, then notify. A wait can end
/// early.
#[derive(Default)]
pub(crate) struct TimedCondvar {
    condvar: Condvar,
    // Set while the waiter uses the alert. Only the waiter writes it, with the
    // mutex locked.
    timed: AtomicBool,
    // None if the system has no descriptor left. Then waits can end late.
    alert: OnceLock<Option<Alert>>,
}

impl TimedCondvar {
    pub(crate) fn wait<'a, T>(&self, held: MutexGuard<'a, T>) -> LockResult<MutexGuard<'a, T>> {
        self.condvar.wait(held)
    }

    /// Wait for a notification or until the limit has passed.
    ///
    /// # Panics
    /// Panics if the mutex is poisoned.
    pub(crate) fn wait_timeout<'a, T>(
        &self,
        mutex: &'a Mutex<T>,
        held: MutexGuard<'a, T>,
        limit: Duration,
    ) -> MutexGuard<'a, T> {
        let Some(alert) = self.alert.get_or_init(Alert::new) else {
            return self.condvar.wait_timeout(held, limit).unwrap().0;
        };
        self.timed.store(true, Ordering::Relaxed);
        drop(held);
        // A notification from here on stays in the alert until this takes it.
        alert.wait(limit);
        let held = mutex.lock().unwrap();
        self.timed.store(false, Ordering::Relaxed);
        held
    }

    /// Call after changing the condition, with or without the mutex.
    ///
    /// If the waiter locked the mutex before that change, its choice above is
    /// visible here. If it locked the mutex afterwards, it saw the change.
    /// A signal that comes too late ends a later wait early.
    pub(crate) fn notify_one(&self) {
        if self.timed.load(Ordering::Relaxed) {
            if let Some(Some(alert)) = self.alert.get() {
                alert.trigger();
            }
        } else {
            self.condvar.notify_one();
        }
    }
}
