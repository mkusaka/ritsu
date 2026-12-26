//! Asynchronous synchronization independent of the calling executor.
//! Locks and channels use async-lock and async-channel respectively.
pub use async_channel::{
    bounded, Receiver, RecvError, SendError, Sender, TryRecvError, TrySendError,
};
pub use async_lock::{Barrier, Mutex, RwLock, Semaphore};

use event_listener::Event;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Default)]
struct Flag {
    cancelled: AtomicBool,
    changed: Event,
}

/// A sticky, shareable signal. Cancellation never interrupts a running poll.
#[derive(Default, Clone)]
pub struct CancellationToken(Arc<Flag>);
impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true only to the caller that performed the transition.
    pub fn cancel(&self) -> bool {
        if self.0.cancelled.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.0.changed.notify(usize::MAX);
        true
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    /// Existing and future callers all observe cancellation. Dropping the
    /// wait unregisters this listener without consuming the signal.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let listener = self.0.changed.listen();
        if !self.is_cancelled() {
            listener.await;
        }
    }
}
