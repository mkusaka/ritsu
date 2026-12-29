//! A bounded queue that gives out the most urgent value first.
//!
//! A higher priority byte is more urgent. Values of the same priority keep their
//! order. A steady flow of urgent values can delay the others without a limit.
//! Senders that wait for room have no order among each other, and their priority
//! does not count until the value is queued.
use super::{RecvError, SendError, TryRecvError, TrySendError};
use crate::primitives::wait_steps::*;
use crate::primitives::DeferredEvent;
use crate::sys::sync::Mutex;
use std::{collections::BTreeMap, sync::Arc};

#[path = "priority_steps.rs"]
mod priority_steps;
use priority_steps::{enqueue, reset_after_extract};

struct State<T> {
    queue: BTreeMap<u128, (u8, T)>,
    next: u64,
    closed: bool,
}
struct Shared<T> {
    state: Mutex<State<T>>,
    limit: usize,
    readable: DeferredEvent,
    writable: DeferredEvent,
}
impl<T> Shared<T> {
    fn notify_closed(&self) {
        self.readable.notify_guarded();
        self.writable.notify_guarded();
    }
    fn close(&self, discard: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let changed = !state.closed;
        state.closed = true;
        let retired = discard.then(|| detach(&mut state.queue));
        drop(state);
        if changed {
            self.notify_closed();
        }
        if let Some(values) = retired {
            crate::primitives::run_batch(values.into_values(), drop);
        }
        changed
    }
}

struct Side<T, const READING: bool>(Arc<Shared<T>>);
impl<T, const READING: bool> Drop for Side<T, READING> {
    fn drop(&mut self) {
        self.0.close(READING);
    }
}
/// A cloneable sending endpoint. Dropping the last clone closes the channel
/// and leaves accepted values readable.
pub struct Sender<T>(Arc<Side<T, false>>);
/// A cloneable receiving endpoint. Clones compete for values. Dropping the
/// last clone closes the channel and drops the values still queued.
pub struct Receiver<T>(Arc<Side<T, true>>);
macro_rules! endpoint {
    ($endpoint:ident) => {
        impl<T> Clone for $endpoint<T> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> $endpoint<T> {
            fn shared(&self) -> &Shared<T> {
                &self.0.as_ref().0
            }
            /// Reject further sends for every endpoint and leave accepted values
            /// readable. Returns true only for the call that closed the channel.
            pub fn close(&self) -> bool {
                self.shared().close(false)
            }
            /// Whether sends are rejected. Accepted values may still be queued.
            pub fn is_closed(&self) -> bool {
                self.shared().state.lock().unwrap().closed
            }
            /// Number of queued values at the time of the call.
            pub fn len(&self) -> usize {
                self.shared().state.lock().unwrap().queue.len()
            }
            /// Whether no value was queued at the time of the call.
            pub fn is_empty(&self) -> bool {
                self.len() == 0
            }
            /// Whether the queue was at capacity at the time of the call.
            pub fn is_full(&self) -> bool {
                self.len() == self.shared().limit
            }
            /// Maximum number of queued values.
            pub fn capacity(&self) -> usize {
                self.shared().limit
            }
        }
    };
}
endpoint!(Sender);
endpoint!(Receiver);

/// Create a channel holding at most `capacity` values across all priorities.
///
/// ```
/// use ritsu::{channel::priority, LocalExecutor};
///
/// let (tx, rx) = priority::bounded(4);
/// LocalExecutor::new().run_until(async {
///     tx.send(1, "background").await.unwrap();
///     tx.send(9, "urgent").await.unwrap();
///     assert_eq!(rx.recv().await, Ok((9, "urgent")));
///     assert_eq!(rx.recv().await, Ok((1, "background")));
/// });
/// ```
///
/// After 2^64 sends without the queue becoming empty the channel closes. All
/// accepted values can still be received.
///
/// # Panics
/// Panics if the capacity is zero.
pub fn bounded<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "priority capacity must be positive");
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: BTreeMap::new(),
            next: 0,
            closed: false,
        }),
        limit: capacity,
        readable: DeferredEvent::default(),
        writable: DeferredEvent::default(),
    });
    (
        Sender(Arc::new(Side(shared.clone()))),
        Receiver(Arc::new(Side(shared))),
    )
}
impl<T> Sender<T> {
    /// Send without waiting. The error returns the value when the channel is full
    /// or closed.
    pub fn try_send(&self, priority: u8, value: T) -> Result<(), TrySendError<T>> {
        self.send_now(priority, value, false)
    }

    fn send_now(&self, priority: u8, value: T, metered: bool) -> Result<(), TrySendError<T>> {
        let shared = self.shared();
        let mut state = shared.state.lock().unwrap();
        if state.closed {
            if metered {
                crate::coop::spend();
            }
            return Err(TrySendError::Closed(value));
        }
        if state.queue.len() >= shared.limit {
            return Err(TrySendError::Full(value));
        }
        let State {
            queue,
            next,
            closed,
        } = &mut *state;
        let first = queue.is_empty();
        let exhausted = enqueue(queue, next, closed, priority, value);
        drop(state);
        if metered {
            crate::coop::spend();
        }
        if exhausted {
            shared.notify_closed();
        } else if first {
            shared.readable.notify_guarded();
        }
        Ok(())
    }
    /// Wait for capacity and send. Fails with the value if the channel closes
    /// first.
    ///
    /// Waiting senders race for freed capacity regardless of their priority or
    /// arrival. Dropping the future before it completes discards the value.
    pub fn send(
        &self,
        priority: u8,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.send_guarded(priority, super::SendInput(Some(value)))
    }

    async fn send_guarded(
        &self,
        priority: u8,
        mut input: super::SendInput<T>,
    ) -> Result<(), SendError<T>> {
        loop {
            std::future::poll_fn(crate::coop::poll_available).await;
            let mut value = input.take();
            drop(input);
            value = match self.send_now(priority, value, true) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Closed(value)) => return Err(SendError(value)),
                Err(TrySendError::Full(value)) => value,
            };
            let listener = self.shared().writable.listen();
            match self.send_now(priority, value, true) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Closed(value)) => return Err(SendError(value)),
                Err(TrySendError::Full(v)) => value = v,
            }
            value = super::wait_with_input(value, listener).await;
            input = super::SendInput(Some(value));
        }
    }
}
impl<T> Receiver<T> {
    /// Take the oldest value of the highest priority without waiting.
    pub fn try_recv(&self) -> Result<(u8, T), TryRecvError> {
        self.recv_now(false)
    }

    fn recv_now(&self, metered: bool) -> Result<(u8, T), TryRecvError> {
        let shared = self.shared();
        let mut state = shared.state.lock().unwrap();
        let full = state.queue.len() == shared.limit;
        let Some((_, payload)) = extract(&mut state.queue) else {
            return Err(if state.closed {
                if metered {
                    crate::coop::spend();
                }
                TryRecvError::Closed
            } else {
                TryRecvError::Empty
            });
        };
        let empty = state.queue.is_empty();
        reset_after_extract(&mut state.next, empty);
        drop(state);
        if metered {
            crate::coop::spend();
        }
        if full {
            shared.writable.notify_guarded();
        }
        Ok(payload)
    }
    /// Wait for a value and return it with its priority. Fails once the channel
    /// is closed and drained. Dropping a pending receive consumes nothing.
    pub async fn recv(&self) -> Result<(u8, T), RecvError> {
        loop {
            std::future::poll_fn(crate::coop::poll_available).await;
            match self.recv_now(true) {
                Ok(pair) => return Ok(pair),
                Err(TryRecvError::Closed) => return Err(RecvError),
                Err(TryRecvError::Empty) => {}
            }
            let listener = self.shared().readable.listen();
            match self.recv_now(true) {
                Ok(pair) => return Ok(pair),
                Err(TryRecvError::Closed) => return Err(RecvError),
                Err(TryRecvError::Empty) => super::wait_for_retry(listener).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_charged_before_notifying_a_peer() {
        use crate::coop;
        use std::{
            future::Future,
            sync::mpsc,
            task::{Context, Wake, Waker},
        };
        struct Check(mpsc::Sender<bool>);
        impl Wake for Check {
            fn wake(self: Arc<Self>) {
                let _ = self.0.send(coop::exhausted());
            }
        }
        fn check(wait: impl Future, commit: impl FnOnce()) {
            let (send, seen) = mpsc::channel();
            let waker = Waker::from(Arc::new(Check(send)));
            let mut wait = std::pin::pin!(wait);
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            coop::scoped(|| {
                for _ in 1..coop::DEFAULT_BUDGET {
                    coop::spend();
                }
                commit();
            });
            assert!(seen.try_recv().unwrap());
        }
        let (tx, rx) = bounded(1);
        check(rx.recv(), || tx.send_now(0, (), true).unwrap());
        check(tx.send(0, ()), || {
            rx.recv_now(true).unwrap();
        });
    }

    #[test]
    fn overtaking_stops_at_the_last_serial_and_retains_the_original_value() {
        let (tx, rx) = bounded(2);
        tx.shared().state.lock().unwrap().next = u64::MAX - 2;
        tx.try_send(0, "old").unwrap();
        for value in ["a", "b"] {
            tx.try_send(1, value).unwrap();
            assert_eq!(rx.try_recv(), Ok((1, value)));
        }
        assert!(tx.is_closed());
        let rejected = tx.try_send(1, "c");
        assert_eq!(rejected, Err(TrySendError::Closed("c")));
        assert_eq!(rx.try_recv(), Ok((0, "old")));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
        assert_eq!(tx.shared().state.lock().unwrap().next, 0);
        assert_eq!(tx.try_send(255, "late"), Err(TrySendError::Closed("late")));
        assert!(tx.is_closed());
    }
}
