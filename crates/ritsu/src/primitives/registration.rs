use super::{Event, Listener};
use std::{sync::Mutex, task::Waker};
use verus_async::waiter::{claim, register};

/// Single registration, linearized by a mutex. Register before inspecting
/// a sticky readiness flag. A wake without a registration is not buffered.
#[derive(Default)]
pub struct AtomicWaker(Mutex<Option<Waker>>);

impl AtomicWaker {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }
    pub fn register(&self, observer: &Waker) {
        let next = observer.clone();
        let old = register(&mut *self.0.lock().unwrap(), next);
        super::retire_observer(old);
    }
    pub fn take(&self) -> Option<Waker> {
        claim(&mut *self.0.lock().unwrap())
    }
    pub fn wake(&self) {
        if let Some(waker) = self.take() {
            super::wake_selected(waker);
        }
    }
}

impl Drop for AtomicWaker {
    fn drop(&mut self) {
        let slot = self
            .0
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        super::retire_observer(claim(slot));
    }
}

/// Explicit FIFO subscriptions. Each selection completes a listener even
/// if it has not yet polled. These are edge notifications, not permits.
/// Use Notify when cancelling a selected waiter must forward a credit.
#[derive(Clone, Default)]
pub struct WaitQueue(Event);
impl WaitQueue {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&self) -> Listener {
        self.0.listen()
    }
    #[inline]
    pub fn wake_one(&self) -> bool {
        let queue = &self.0;
        let next = queue.0.lock().unwrap().select();
        if let Some((_, waker)) = next {
            if let Some(w) = waker {
                super::wake_selected(w);
            }
            true
        } else {
            false
        }
    }
    pub fn wake_all(&self) -> usize {
        self.0.notify_all()
    }
    pub fn len(&self) -> usize {
        let queue = &self.0;
        let guard = queue.0.lock().unwrap();
        guard.tail.len() + usize::from(guard.head.is_some())
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
