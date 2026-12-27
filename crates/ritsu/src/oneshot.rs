//! Single-use asynchronous handoff. The payload and observer share one
//! mutex, so publication never races a second lock for notification.
use crate::primitives::{retire_committed, wake_committed, AtomicWaker};
use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use verus_async::waiter::{claim, register};

impl verus_memory::Observer for AtomicWaker {
    fn notify(&self) {
        // The slot has already changed. Observer::notify must return normally.
        deliver(self.take());
    }
}

include!("oneshot_steps.rs");
macro_rules! run { ($($i:item)*)=>{$($i)*}; }
macro_rules! internal_slot {
    ($slot:item $error:item $($i:item)*)=>{ $slot #[doc(hidden)] $error $($i)* };
}
verus_memory::slot_transitions!(internal_slot);
oneshot_steps!(run);

type Shared<T> = Arc<Mutex<(Slot<T>, Option<Waker>)>>;
/// The sending side. Dropping it without sending resolves the receiver with
/// [`Closed`].
pub struct Sender<T>(Option<Shared<T>>);
/// A future for the value. It resolves with [`Closed`] if the sender is
/// dropped without sending.
///
/// Dropping the receiver makes a later [`Sender::send`] return its value, and
/// drops a value that was already sent. Polling again after completion returns
/// [`Closed`].
pub struct Receiver<T>(Option<Shared<T>>);

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sender").finish_non_exhaustive()
    }
}
impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Receiver").finish_non_exhaustive()
    }
}

/// The sender dropped without sending a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the sender was dropped without sending")
    }
}
impl std::error::Error for Closed {}

/// Create a channel for a single value.
///
/// ```
/// use ritsu::{oneshot, LocalExecutor};
///
/// let (tx, rx) = oneshot::channel();
/// std::thread::spawn(move || tx.send(42).unwrap());
/// assert_eq!(LocalExecutor::new().run_until(rx), Ok(42));
///
/// let (tx, rx) = oneshot::channel::<u8>();
/// drop(tx);
/// assert_eq!(LocalExecutor::new().run_until(rx), Err(oneshot::Closed));
/// ```
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Mutex::new((Slot::Empty, None)));
    (Sender(Some(shared.clone())), Receiver(Some(shared)))
}

fn deliver(observer: Option<Waker>) {
    if let Some(observer) = observer {
        // A hostile callback must not turn abandonment during unwind
        // into a double panic or kill a shared worker.
        wake_committed(observer);
    }
}

impl<T> Sender<T> {
    /// Send without waiting. Returns the value if the receiver was dropped.
    /// Success does not guarantee that the receiver will observe the value.
    pub fn send(mut self, value: T) -> Result<(), T> {
        let shared = self.0.take().unwrap();
        let mut state = shared.lock().unwrap();
        let (slot, waiting) = &mut *state;
        let (result, observer) = complete(slot, waiting, value);
        drop(state);
        deliver(observer);
        result
    }
}
impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let Some(shared) = self.0.take() else { return };
        let mut state = shared.lock().unwrap();
        let (slot, waiting) = &mut *state;
        let (old, observer) = retire(slot, waiting);
        drop(state);
        deliver(observer);
        drop(old);
    }
}

impl<T> Future for Receiver<T> {
    type Output = Result<T, Closed>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.is_ready() {
            // Yield before taking the value. Without one, register as usual,
            // so an idle receiver neither spins nor keeps an outdated waker.
            std::task::ready!(crate::coop::poll_available(cx));
        }
        let result = self.poll_unmetered(cx);
        if result.is_ready() {
            crate::coop::spend();
        }
        result
    }
}
impl<T> Receiver<T> {
    fn is_ready(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|shared| !matches!(shared.lock().unwrap().0, Slot::Empty))
    }
    // Virtual timers must fire even if a busy sibling used up the budget.
    pub(crate) fn poll_unmetered(&mut self, cx: &mut Context<'_>) -> Poll<Result<T, Closed>> {
        let Some(shared) = &self.0 else {
            return Poll::Ready(Err(Closed));
        };
        let next = cx.waker().clone();
        let mut state = shared.lock().unwrap();
        let (slot, waiting) = &mut *state;
        let (result, prior, cleanup) = poll_once(slot, waiting, next);
        drop(state);
        let result = match result {
            Err(TryTakeError::Empty) => {
                crate::primitives::retire_observer(prior);
                return Poll::Pending;
            }
            Err(TryTakeError::Closed) => Err(Closed),
            Ok(value) => Ok(value),
        };
        // The terminal take already closed the slot and retired the waker.
        self.0 = None;
        retire_committed(prior);
        retire_committed(cleanup);
        Poll::Ready(result)
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let Some(shared) = self.0.take() else { return };
        let mut state = shared.lock().unwrap();
        let (slot, waiting) = &mut *state;
        let (response, observer) = retire(slot, waiting);
        drop(state);
        drop(response);
        crate::primitives::retire_observer(observer);
    }
}
