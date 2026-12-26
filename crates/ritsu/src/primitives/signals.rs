//! Coalescing asynchronous notifications and single-consumer thread parking.
use super::{release, Acquire, Pool, Shared, Tickets};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Condvar, Mutex,
    },
    task::{Context, Poll},
    time::Duration,
};

/// Wake one queued listener in FIFO order, or remember one signal for later.
/// Repeated signals with no pending listener coalesce.
#[derive(Clone)]
pub struct Notify(Shared);

impl Default for Notify {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Pool {
            coalesce: true,
            free: 0,
            queue: Tickets::default(),
        })))
    }
}

impl Notify {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn notify_one(&self) {
        release(&self.0);
    }

    /// Queue on the first pending poll. Dropping a selected future forwards
    /// its signal or merges it with an already stored signal.
    pub fn notified(&self) -> Notified {
        Notified(Acquire {
            pool: Some(self.0.clone()),
            ticket: None,
        })
    }
}

#[must_use]
pub struct Notified(Acquire);

impl Future for Notified {
    type Output = ();

    #[inline]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Observe and consume the signal without constructing an RAII permit.
        Pin::new(&mut self.0).poll_grant(cx).map(drop)
    }
}

include!("park.rs");

/// A single blocking consumer with one buffered wake. A parked thread
/// cannot drive other tasks. Use Notify inside an asynchronous task.
#[derive(Default)]
pub struct Parker(Arc<ParkState>);

impl Parker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn unparker(&self) -> Unparker {
        Unparker(self.0.clone())
    }

    pub fn park(&mut self) {
        self.0.park();
    }

    /// Return true if a signal was consumed, false on timeout.
    pub fn park_timeout(&mut self, duration: Duration) -> bool {
        if self.0.claim() {
            return true;
        }
        let guard = self.0.sleeping.lock().unwrap();
        let (_guard, _) = self
            .0
            .changed
            .wait_timeout_while(guard, duration, |_| self.0.waiting())
            .unwrap();
        self.0.finish()
    }
}

/// Shareable wake handle. Multiple wakes before a park merge into one.
#[derive(Clone)]
pub struct Unparker(Arc<ParkState>);

impl Unparker {
    pub fn unpark(&self) {
        self.0.wake();
    }
}
