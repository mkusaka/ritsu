//! Coalescing asynchronous notifications and single-consumer thread parking.
use super::{release, take_signal, Acquire, Pool, RegisteredTickets, Shared};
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
        Self::with_signal(false)
    }
}

impl Notify {
    fn with_signal(raised: bool) -> Self {
        Self(Arc::new(Mutex::new(Pool {
            coalesce: true,
            free: usize::from(raised),
            queue: RegisteredTickets::default(),
        })))
    }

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

/// One stored signal, consumed by one successful wait. Setting an already
/// signaled event coalesces. A queued waiter receives a reserved signal.
#[derive(Clone, Default)]
pub struct AutoResetEvent(Notify);

impl AutoResetEvent {
    pub fn new(raised: bool) -> Self {
        Self(Notify::with_signal(raised))
    }

    pub fn set(&self) {
        self.0.notify_one();
    }

    /// Register on first poll. Cancellation forwards a reserved signal.
    pub fn wait(&self) -> Notified {
        self.0.notified()
    }

    /// Consume a buffered signal without bypassing an earlier waiter.
    pub fn try_wait(&self) -> bool {
        let notify = &self.0;
        take_signal(&mut notify.0.lock().unwrap().free)
    }

    /// Reserved signals are excluded.
    pub fn is_set(&self) -> bool {
        let notify = &self.0;
        notify.0.lock().unwrap().free != 0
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

#[cfg(test)]
mod tests {
    use super::super::{poll_credit, stage_lease, Delivery};
    use super::*;
    use std::task::Waker;

    #[test]
    fn staged_signal_unwind_merges_only_when_no_peer_is_waiting() {
        for with_peer in [false, true] {
            let event = AutoResetEvent::default();
            let mut first = event.wait();
            let mut second = event.wait();
            let mut cx = Context::from_waker(Waker::noop());
            assert!(Pin::new(&mut first).poll(&mut cx).is_pending());
            if with_peer {
                assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
            }
            event.set();
            let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut state = first.0.pool.as_ref().unwrap().lock().unwrap();
                let Pool { free, queue, .. } = &mut *state;
                let (ready, retired) = poll_credit(
                    &mut queue.pending,
                    &mut queue.next,
                    &mut first.0.ticket,
                    free,
                    Waker::noop().clone(),
                );
                drop(state);
                let _delivery = Delivery(stage_lease(&mut first.0.pool, ready));
                drop(retired);
                // A publication can occur during disposal of the unused
                // observer. Force the unwind before commit_lease.
                event.set();
                panic!("observer disposal");
            }));
            assert!(failure.is_err());
            assert!(first.0.pool.is_none() && first.0.ticket.is_none());
            drop(first);
            if with_peer {
                assert!(Pin::new(&mut second).poll(&mut cx).is_ready());
            }
            assert!(event.try_wait());
            assert!(!event.try_wait());
        }
    }
}
