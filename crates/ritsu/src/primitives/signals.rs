//! Coalescing asynchronous notifications and single-consumer thread parking.
use super::{release, take_signal, Acquire, Pool, RegisteredTickets, Shared};
// The name that the shared parking steps expect.
use crate::timed::TimedCondvar as Condvar;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

/// A signal for one waiting task at a time.
///
/// [`Notify::notify_one`] wakes the oldest queued waiter, or stores one signal
/// if nobody is queued. Further signals while one is stored merge into it, so
/// keep the actual state elsewhere and recheck it after waking. Clones share
/// the same signal. There is no broadcast. Use
/// [`Event`](crate::sync::Event) or
/// [`CancellationToken`](crate::sync::CancellationToken) for that.
///
/// ```
/// use ritsu::{sync::Notify, LocalExecutor};
///
/// let notify = Notify::new();
/// let remote = notify.clone();
/// let worker = std::thread::spawn(move || remote.notify_one());
/// // Works in either order, because an early signal is stored.
/// LocalExecutor::new().run_until(notify.notified());
/// worker.join().unwrap();
/// ```
#[derive(Clone)]
pub struct Notify(Shared);

impl Default for Notify {
    fn default() -> Self {
        Self::with_signal(false)
    }
}

impl Notify {
    fn with_signal(raised: bool) -> Self {
        let pool = crate::sys::sync::Mutex::new(Pool {
            coalesce: true,
            free: usize::from(raised),
            queue: RegisteredTickets::default(),
        });
        #[cfg(feature = "runtime-debug")]
        let pool = super::PoolCell {
            inner: pool,
            debug: None,
        };
        Self(Arc::new(pool))
    }

    /// Create an instance without a stored signal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Wake the oldest queued waiter, or store a signal for the next one.
    #[inline]
    pub fn notify_one(&self) {
        release(&self.0);
    }

    /// Wait for a signal and consume it. A poll registers when no signal is
    /// stored. Budget deferral alone does not register.
    ///
    /// A future that was woken and is then only kept, neither polled nor dropped, keeps its
    /// signal from the others. Drop a pending wait, instead of keeping it across other work.
    pub fn notified(&self) -> Notified {
        Notified(Acquire {
            pool: Some(self.0.clone()),
            ticket: None,
            #[cfg(feature = "runtime-debug")]
            attempt: None,
        })
    }
}

/// The future returned by [`Notify::notified`] and [`AutoResetEvent::wait`].
///
/// Dropping it leaves the queue. If it was already selected, its signal passes
/// to the next waiter or merges with a stored one.
///
/// # Panics
/// Panics if polled again after completing.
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

/// A flag that one successful wait consumes. Setting a flag that is already
/// set has no effect. This is [`Notify`] with an initial state and a
/// nonblocking check.
#[derive(Clone, Default)]
pub struct AutoResetEvent(Notify);

impl AutoResetEvent {
    /// Create an event that is initially set if `raised` is true.
    pub fn new(raised: bool) -> Self {
        Self(Notify::with_signal(raised))
    }

    /// Release the oldest queued waiter, or set the flag if nobody is queued.
    pub fn set(&self) {
        self.0.notify_one();
    }

    /// Wait for the flag and clear it. A poll registers when the flag is clear.
    /// Cancellation passes a reserved signal on.
    ///
    /// A future that was released and is then only kept, neither polled nor dropped, keeps
    /// its signal from the others. Drop a pending wait, instead of keeping it across other
    /// work.
    pub fn wait(&self) -> Notified {
        self.0.notified()
    }

    /// Clear the flag and return whether it was set. This never takes a signal
    /// already assigned to a waiter.
    pub fn try_wait(&self) -> bool {
        let notify = &self.0;
        take_signal(&mut notify.0.lock().unwrap().free)
    }

    /// Whether the flag is set. Signals assigned to a waiter are excluded.
    pub fn is_set(&self) -> bool {
        let notify = &self.0;
        notify.0.lock().unwrap().free != 0
    }
}

include!("park.rs");

/// Blocks one thread until it is unparked, with one buffered wake.
///
/// A parked thread cannot drive other tasks. Use [`Notify`] inside an
/// asynchronous task.
#[derive(Default)]
pub struct Parker(Arc<ParkState>);

impl Parker {
    /// Create a parker without a buffered wake.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a handle that can wake this parker from any thread.
    pub fn unparker(&self) -> Unparker {
        Unparker(self.0.clone())
    }

    /// Block the thread until a wake arrives and consume it. Returns immediately
    /// if one is buffered.
    pub fn park(&mut self) {
        self.0.park();
    }

    /// Like [`Parker::park`] with a limit. Returns true if a wake was consumed and
    /// false on timeout.
    pub fn park_timeout(&mut self, duration: Duration) -> bool {
        if self.0.claim() {
            return true;
        }
        let start = Instant::now();
        let mut guard = self.0.sleeping.lock().unwrap();
        while self.0.waiting() {
            let rest = duration.saturating_sub(start.elapsed());
            if rest.is_zero() {
                break;
            }
            guard = self.0.changed.wait_timeout(&self.0.sleeping, guard, rest);
        }
        self.0.finish()
    }
}

/// A cloneable wake handle for a [`Parker`]. Multiple wakes before a park merge
/// into one.
#[derive(Clone)]
pub struct Unparker(Arc<ParkState>);

impl Unparker {
    /// Wake the parked thread, or buffer the wake for its next park.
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
