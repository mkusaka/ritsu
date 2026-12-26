//! Single-use asynchronous handoff between threads or local tasks.
use crate::primitives::AtomicWaker;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use verus_memory::{Publisher, TryTakeError};

impl verus_memory::Observer for AtomicWaker {
    fn notify(&self) {
        self.wake();
    }
}

pub struct Sender<T>(Publisher<T, AtomicWaker>);

pub struct Receiver<T> {
    slot: verus_memory::Receiver<T, AtomicWaker>,
}

/// The sender dropped without sending a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let (tx, slot) = verus_memory::observed(AtomicWaker::new());
    (Sender(tx), Receiver { slot })
}

impl<T> Sender<T> {
    /// Returns the value if the receiver has already closed.
    pub fn send(self, value: T) -> Result<(), T> {
        self.0.publish(value)
    }
}

impl<T> Future for Receiver<T> {
    type Output = Result<T, Closed>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // Register before checking so a racing send is observed or wakes us.
        self.slot.observer().register(cx.waker());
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
        drop(self.slot.observer().take());
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.unregister();
    }
}
