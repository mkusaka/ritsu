//! An experiment with a queue of seven places. Use [`crate::channel::mpsc`] instead,
//! which has any capacity and serves waiting senders in order.
pub use crate::channel::{RecvError, SendError, TryRecvError, TrySendError};
use crate::primitives::DeferredEvent;
use crate::sys::sync::Mutex;
use std::sync::Arc;
/// The number of places, seven.
pub const CAPACITY: usize = tickets::CAPACITY;
use verus_memory::tickets;

#[path = "mailbox_steps.rs"]
mod mailbox_steps;
use mailbox_steps::{install, reclaim, retire, vacancy};

#[path = "mailbox_retry.rs"]
mod retry;
use retry::{resolve_receive, resolve_send};

struct Slots<T> {
    values: [Option<T>; CAPACITY],
    closed: bool,
}

struct Inner<T> {
    slots: Mutex<Slots<T>>,
    tickets: tickets::Word,
    readable: DeferredEvent,
    writable: DeferredEvent,
}

impl<T> Inner<T> {
    fn close(&self) -> bool {
        {
            let mut slots = self.slots.lock().unwrap();
            if slots.closed {
                return false;
            }
            slots.closed = true;
            self.tickets.close();
        }
        self.writable.notify_guarded();
        self.readable.notify_guarded();
        true
    }
}

// The receiver owns Inner independently, so last producer drop seals admission.
struct Producers<T>(Arc<Inner<T>>);
impl<T> Drop for Producers<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// A cloneable sending endpoint. Dropping the last clone closes the channel
/// and leaves accepted values readable.
pub struct Sender<T>(Arc<Producers<T>>);
impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
/// The only receiver. Dropping it closes the channel and drops the values
/// still queued.
pub struct Receiver<T> {
    inner: Arc<Inner<T>>,
}

/// Create a channel that holds at most [`CAPACITY`] values.
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let inner = Arc::new(Inner {
        slots: Mutex::new(Slots {
            values: std::array::from_fn(|_| None),
            closed: false,
        }),
        tickets: tickets::Word::new(),
        readable: DeferredEvent::default(),
        writable: DeferredEvent::default(),
    });
    (
        Sender(Arc::new(Producers(inner.clone()))),
        Receiver { inner },
    )
}

impl<T> Sender<T> {
    /// Send without waiting. The error returns the value when the channel is full or
    /// closed.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.send_now(value, false)
    }

    fn send_now(&self, value: T, metered: bool) -> Result<(), TrySendError<T>> {
        let inner = &self.0.as_ref().0;
        {
            let mut slots = inner.slots.lock().unwrap();
            if slots.closed {
                return Err(TrySendError::Closed(value));
            }
            let Some(id) = vacancy(&slots.values) else {
                return Err(TrySendError::Full(value));
            };
            // Each occupied slot has one live ticket. Neither close nor
            // receive can intervene between ticket commit and assignment.
            inner
                .tickets
                .try_send(id)
                .expect("free slot implies ticket capacity");
            install(&mut slots.values, id, value);
        }
        // A synchronous observer can reenter this task's budget.
        if metered {
            crate::coop::spend();
        }
        inner.readable.notify_guarded();
        Ok(())
    }

    /// Wait for a free slot and send. Fails with the value on closure.
    ///
    /// Every freed slot wakes all waiting senders and they race for it, so there
    /// is no FIFO order between them. Dropping the future before it completes
    /// discards the value.
    pub fn send(
        &self,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.send_guarded(crate::channel::SendInput(Some(value)))
    }

    async fn send_guarded(
        &self,
        mut input: crate::channel::SendInput<T>,
    ) -> Result<(), SendError<T>> {
        let mut listener = None;
        loop {
            std::future::poll_fn(crate::coop::poll_available).await;
            let mut value = input.take();
            drop(input);
            value = match resolve_send(self.send_now(value, true)) {
                Ok(done) => {
                    if done.is_err() {
                        crate::coop::spend();
                    }
                    return done.map_err(SendError);
                }
                Err(v) => v,
            };
            if let Some(wait) = listener.take() {
                value = crate::channel::wait_with_input(value, wait).await;
            } else {
                listener = Some(self.0.as_ref().0.writable.listen());
            }
            input = crate::channel::SendInput(Some(value));
        }
    }
}

impl<T> Receiver<T> {
    /// Stop new sends. Existing values remain readable. Returns true only for the
    /// call that closed the channel.
    pub fn close(&self) -> bool {
        self.inner.close()
    }

    /// Take the oldest value without waiting.
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.inner.recv_now(false)
    }

    /// Wait for the oldest value. Fails only after closure and draining.
    /// Dropping a pending receive consumes nothing.
    pub async fn recv(&mut self) -> Result<T, RecvError> {
        let mut listener = None;
        loop {
            std::future::poll_fn(crate::coop::poll_available).await;
            if let Some(done) = resolve_receive(self.inner.recv_now(true)) {
                if done.is_none() {
                    crate::coop::spend();
                }
                return done.ok_or(RecvError);
            }
            if let Some(wait) = listener.take() {
                crate::channel::wait_for_retry(wait).await;
            } else {
                listener = Some(self.inner.readable.listen());
            }
        }
    }
}
impl<T> Inner<T> {
    fn recv_now(&self, metered: bool) -> Result<T, TryRecvError> {
        let value = {
            let mut slots = self.slots.lock().unwrap();
            let id = self.tickets.try_recv().map_err(|error| match error {
                tickets::RecvError::Empty => TryRecvError::Empty,
                tickets::RecvError::Closed => TryRecvError::Closed,
            })?;
            reclaim(&mut slots.values, id)
        };
        if metered {
            crate::coop::spend();
        }
        // Cancellation of a notified sender cannot strand a free slot.
        self.writable.notify_guarded();
        Ok(value)
    }
}
impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
        // Run user destructors outside the mutex even if senders survive.
        let discarded = retire(&mut self.inner.slots.lock().unwrap().values);
        crate::primitives::run_batch(discarded, drop);
    }
}
