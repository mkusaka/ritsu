use super::{Event, Listener};
use crate::sys::sync::Mutex;
use std::task::Waker;
use verus_async::waiter::{claim, register};

/// A slot for the waker of one waiting task, for writing futures by hand.
///
/// Register before checking the readiness flag. A wake without a registration
/// is not remembered. A new registration replaces the previous one without
/// waking it. Despite the name, a mutex protects the slot.
#[derive(Default)]
pub struct AtomicWaker(Mutex<Option<Waker>>);

impl AtomicWaker {
    /// Create an empty slot.
    #[cfg(not(ritsu_model))]
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }
    /// A lock of a model cannot be created in a constant.
    #[cfg(ritsu_model)]
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }
    /// Store a clone of the waker, replacing any earlier one.
    pub fn register(&self, observer: &Waker) {
        let next = observer.clone();
        let old = register(&mut *self.0.lock().unwrap(), next);
        super::retire_observer(old);
    }
    /// Remove the stored waker without waking it.
    pub fn take(&self) -> Option<Waker> {
        claim(&mut *self.0.lock().unwrap())
    }
    /// Remove and wake the stored waker, if any.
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

/// Waiting listeners that are woken one by one, in the order of registration.
///
/// A wake completes its listener even before the first poll. It is lost if that
/// listener is dropped afterwards. Use [`Notify`](super::Notify) if the next one must
/// get it then.
#[derive(Clone, Default)]
pub struct WaitQueue(Event);
impl WaitQueue {
    /// Create an empty queue.
    pub fn new() -> Self {
        Self::default()
    }
    /// Join the back of the queue immediately, before the first poll.
    pub fn register(&self) -> Listener {
        self.0.listen()
    }
    /// Complete the oldest listener. Returns false if nobody was registered, in
    /// which case nothing is remembered. Returning true does not mean the listener
    /// still runs. It may be dropped after being selected, losing the wake.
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
    /// Complete every current listener and return their count.
    pub fn wake_all(&self) -> usize {
        self.0.notify_all()
    }
    /// Number of registered listeners that have not been selected.
    pub fn len(&self) -> usize {
        let queue = &self.0;
        let guard = queue.0.lock().unwrap();
        guard.tail.len() + usize::from(guard.head.is_some())
    }
    /// Whether no listener is registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
