//! Single-use asynchronous handoff between threads or local tasks.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use verus_async::waiter::{claim, register};
use verus_memory::{Publisher, TryTakeError};

type Waiter = Arc<Mutex<Option<Waker>>>;

pub struct Sender<T> {
    slot: Option<Publisher<T>>,
    waiter: Waiter,
}

pub struct Receiver<T> {
    slot: verus_memory::Receiver<T>,
    waiter: Waiter,
}

/// The sender dropped without sending a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = verus_memory::oneshot();
    let waiter = Arc::new(Mutex::new(None));
    (
        Sender {
            slot: Some(tx),
            waiter: waiter.clone(),
        },
        Receiver { slot: rx, waiter },
    )
}

impl<T> Sender<T> {
    /// Returns the value if the receiver has already closed.
    pub fn send(mut self, value: T) -> Result<(), T> {
        self.slot.take().unwrap().publish(value)
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        // Publish or close before taking the waiter. Wake outside the lock.
        drop(self.slot.take());
        let waiter = claim(&mut *self.waiter.lock().unwrap());
        if let Some(w) = waiter {
            w.wake();
        }
    }
}

impl<T> Future for Receiver<T> {
    type Output = Result<T, Closed>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // Register before checking so a racing send is observed or wakes us.
        let next = cx.waker().clone();
        let old = register(&mut *self.waiter.lock().unwrap(), next);
        drop(old);
        let result = match self.slot.try_take() {
            Err(TryTakeError::Empty) => return Poll::Pending,
            Err(TryTakeError::Closed) => Err(Closed),
            Ok(value) => Ok(value),
        };
        self.unregister();
        Poll::Ready(result)
    }
}

impl<T> Receiver<T> {
    fn unregister(&self) {
        let old = claim(&mut *self.waiter.lock().unwrap());
        drop(old);
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.unregister();
    }
}
