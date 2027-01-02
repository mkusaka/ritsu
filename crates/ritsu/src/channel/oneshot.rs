//! A channel for one value, for example the result of some work.
//!
//! Sending does not wait for a receive. Both ends work on any thread and with any executor.
use crate::primitives::{retire_committed, wake_committed, AtomicWaker};
use crate::sys::sync::Mutex;
use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use verus_async::waiter::{claim, register};
use verus_memory::transitions::{close, publish, take, Slot, TryTakeError};

#[path = "oneshot_steps.rs"]
mod steps;
use steps::{complete, poll_once, retire};

impl verus_memory::Observer for AtomicWaker {
    fn notify(&self) {
        // The slot has already changed. Observer::notify must return normally.
        deliver(self.take());
    }
}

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
/// use ritsu::{channel::oneshot, LocalExecutor};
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
        #[cfg(feature = "runtime-debug")]
        let _source = crate::runtime_debug::from(crate::runtime_debug::Event::Channel, 0);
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
        let result = self.poll_with(cx, true, Waker::clone);
        #[cfg(feature = "runtime-debug")]
        if result.is_pending() {
            crate::runtime_debug::waiting(crate::runtime_debug::Wait::Channel);
        }
        if result.is_ready() {
            crate::coop::spend();
        }
        result
    }
}
impl<T> Receiver<T> {
    // Virtual timers must fire even if a busy sibling used up the budget.
    pub(crate) fn poll_unmetered(&mut self, cx: &mut Context<'_>) -> Poll<Result<T, Closed>> {
        self.poll_with(cx, false, Waker::clone)
    }

    fn poll_with(
        &mut self,
        cx: &mut Context<'_>,
        metered: bool,
        prepare: impl FnOnce(&Waker) -> Waker,
    ) -> Poll<Result<T, Closed>> {
        let Some(shared) = &self.0 else {
            return Poll::Ready(Err(Closed));
        };
        let next = prepare(cx.waker());
        let mut state = shared.lock().unwrap();
        let (slot, waiting) = &mut *state;
        // Check the terminal state and take it under one lock. An empty
        // slot still needs registration, even with no budget left.
        if metered && !matches!(slot, Slot::Empty) && crate::coop::exhausted() {
            drop(state);
            retire_committed(Some(next));
            return crate::coop::defer(cx);
        }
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
        // A stored reply can have a panicking destructor. Preserve its
        // failure on ordinary cancellation and an existing panic on unwind.
        if let Slot::Full(value) = response {
            crate::primitives::run_batch(std::iter::once(value), drop);
        }
        crate::primitives::retire_observer(observer);
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::coop;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        task::Wake,
    };

    struct Signal(Shared<u8>, AtomicUsize);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            assert!(self.0.try_lock().is_ok(), "wake under the slot lock");
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn slot_observer_notifies_and_consumes_its_registration() {
        let (_tx, rx) = channel();
        let signal = Arc::new(Signal(rx.0.as_ref().unwrap().clone(), AtomicUsize::new(0)));
        let observer = AtomicWaker::new();
        observer.register(&Waker::from(signal.clone()));
        verus_memory::Observer::notify(&observer);
        verus_memory::Observer::notify(&observer);
        assert_eq!(signal.1.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn exhausted_receiver_defers_a_racing_send_or_close() {
        for publish in [true, false] {
            let (tx, mut rx) = channel();
            let signal = Arc::new(Signal(rx.0.as_ref().unwrap().clone(), AtomicUsize::new(0)));
            let waker = Waker::from(signal.clone());
            let mut cx = Context::from_waker(&waker);
            coop::scoped(|| {
                for _ in 0..coop::DEFAULT_BUDGET {
                    coop::spend();
                }
                // Waker cloning is arbitrary code. Complete the sender
                // exactly where cloning can race the readiness decision.
                let result = rx.poll_with(&mut cx, true, |observer| {
                    if publish {
                        tx.send(7).unwrap();
                    } else {
                        drop(tx);
                    }
                    observer.clone()
                });
                assert!(result.is_pending());
                assert_eq!(signal.1.load(Ordering::Relaxed), 1);
            });
            let expected = if publish { Ok(7) } else { Err(Closed) };
            assert_eq!(Pin::new(&mut rx).poll(&mut cx), Poll::Ready(expected));
        }
    }

    #[test]
    fn discarded_preparation_cannot_interrupt_the_self_wake() {
        struct FailDrop(Arc<AtomicUsize>);
        impl Wake for FailDrop {
            fn wake(self: Arc<Self>) {
                drop(self);
            }
        }
        impl Drop for FailDrop {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
                panic!("prepared observer");
            }
        }

        let (tx, mut rx) = channel();
        tx.send(11).unwrap();
        let signal = Arc::new(Signal(rx.0.as_ref().unwrap().clone(), AtomicUsize::new(0)));
        let waker = Waker::from(signal.clone());
        let mut cx = Context::from_waker(&waker);
        let drops = Arc::new(AtomicUsize::new(0));
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            let next = Waker::from(Arc::new(FailDrop(drops.clone())));
            let result = rx.poll_with(&mut cx, true, |_| next);
            assert!(result.is_pending());
            assert_eq!(drops.load(Ordering::Relaxed), 1);
            assert_eq!(signal.1.load(Ordering::Relaxed), 1);
        });
        assert_eq!(Pin::new(&mut rx).poll(&mut cx), Poll::Ready(Ok(11)));
    }

    #[test]
    fn exhausted_empty_receiver_registers_without_spinning() {
        let (tx, mut rx) = channel();
        let signal = Arc::new(Signal(rx.0.as_ref().unwrap().clone(), AtomicUsize::new(0)));
        let waker = Waker::from(signal.clone());
        let mut cx = Context::from_waker(&waker);
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            assert!(Pin::new(&mut rx).poll(&mut cx).is_pending());
            assert_eq!(signal.1.load(Ordering::Relaxed), 0);
            tx.send(9).unwrap();
            assert_eq!(signal.1.load(Ordering::Relaxed), 1);
            assert_eq!(rx.poll_unmetered(&mut cx), Poll::Ready(Ok(9)));
        });
    }
}
