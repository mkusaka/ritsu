//! The queue between the children of a [`ReadySet`](super::children::ReadySet) and its owner, and
//! what the set needs from the handle of a child.
use super::discard;
use crate::sys::sync::Mutex;
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};
use verus_async::completion_queue::{publish, select, take_ready};
use verus_async::waiter::claim;
use verus_memory::Key;

/// The handle of a child in a [`ReadySet`](super::children::ReadySet).
pub trait Member {
    /// What the child leaves.
    type Output;
    /// Take the output, or keep what `make` returns and signal it once as soon as the
    /// output is there.
    fn poll_member(&mut self, make: impl FnOnce() -> Completion) -> Poll<Self::Output>;
}

#[derive(Default)]
struct State {
    queue: VecDeque<Key>,
    waiter: Option<Waker>,
}
/// Keys of children that may be polled, and who waits for the next one.
#[derive(Default)]
pub(super) struct Ready(Mutex<State>);
impl Ready {
    pub(super) fn push(&self, key: Key) {
        let waiter = {
            let mut guard = self.0.lock().unwrap();
            let State { queue, waiter } = &mut *guard;
            publish(queue, waiter, key)
        };
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
    pub(super) fn take(&self) -> Option<Key> {
        take_ready(&mut self.0.lock().unwrap().queue)
    }
    /// Wait for the next key.
    pub(super) fn next(&self) -> Next<'_> {
        Next {
            ready: self,
            registered: false,
        }
    }
    pub(super) fn completion(this: &Arc<Self>, key: Key) -> impl FnOnce() -> Completion + use<'_> {
        move || Completion {
            key,
            ready: this.clone(),
        }
    }
}

/// Installed once for a pending child. Only its end can signal this. Withdrawal drops it
/// without publishing. No child retains the parent waker.
pub struct Completion {
    key: Key,
    ready: Arc<Ready>,
}
#[cfg(feature = "internals")]
impl Completion {
    /// The output of the child can be taken.
    pub fn signal(self) {
        self.ready.push(self.key);
    }
}

/// For handles that keep a waker. It must be called once at most.
impl Wake for Completion {
    fn wake(self: Arc<Self>) {
        self.ready.push(self.key);
    }
}

pub(super) struct Next<'a> {
    ready: &'a Ready,
    registered: bool,
}
impl Future for Next<'_> {
    type Output = Key;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Key> {
        let next = cx.waker().clone();
        let (key, retired) = {
            let mut guard = self.ready.0.lock().unwrap();
            let State { queue, waiter } = &mut *guard;
            select(queue, waiter, next)
        };
        self.registered = key.is_none();
        // Once removed, a key must be delivered even if the displaced
        // registration invokes a faulty destructor.
        discard(retired);
        match key {
            Some(key) => Poll::Ready(key),
            None => Poll::Pending,
        }
    }
}
impl Drop for Next<'_> {
    fn drop(&mut self) {
        if self.registered {
            let observer = claim(&mut self.ready.0.lock().unwrap().waiter);
            discard(observer);
        }
    }
}

#[cfg(test)]
mod tests;
