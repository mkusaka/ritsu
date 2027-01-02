//! Locks and signals for tasks. They work with any executor.
//!
//! | Type | Use it for |
//! | --- | --- |
//! | [`Mutex`], [`RwLock`], [`Condvar`] | Shared state held across an await |
//! | [`Semaphore`] | Limiting concurrency |
//! | [`Notify`], [`AutoResetEvent`] | Waking one task, with one stored signal |
//! | [`Event`], [`ManualResetEvent`], [`VersionedEvent`] | Waking all tasks |
//! | [`CancellationToken`] | Asking tasks to stop |
//! | [`Barrier`], [`Phaser`], [`CountdownLatch`], [`WaitGroup`] | Meeting points and completion counts |
//! | [`OnceCell`] | Asynchronous initialization |
//!
//! Channels are in [`crate::channel`]. Use the standard library's locks for short critical
//! sections without an await.
pub use crate::primitives::{
    Acquire, AutoResetEvent, Event, Listener, ManualResetEvent, ManualWait, Notified, Notify,
    OwnedPermit, Semaphore, VersionListener, VersionedEvent,
};
mod initialization;
pub use initialization::{Condvar, OnceCell};
mod phaser;
pub use phaser::{Party, Phaser};
mod groups;
pub(crate) use groups::InlineLatch;
pub use groups::{Barrier, BarrierWaitResult, CountdownLatch, WaitGroup, WaitGuard};
mod locks;
pub use locks::{
    Lock, Mutex, MutexGuard, OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock,
    RwLockReadGuard, RwLockWriteGuard,
};

use crate::primitives::{wake_batch, RegisteredTickets, Ticket};
use crate::sys::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex as Cell,
};
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use verus_async::sticky_broadcast;
include!("sync/token_steps.rs");
macro_rules! token_items { ($($item:item)*) => { $($item)* }; }
token_steps!(token_items);

#[derive(Default)]
struct Flag {
    cancelled: AtomicBool,
    waiting: Cell<RegisteredTickets>,
}

/// A signal that, once raised, stays raised for all clones.
///
/// It only informs tasks that check or await it. It does not stop a future by
/// itself. Dropping a token does not cancel, and there are no child tokens.
///
/// ```
/// use ritsu::{future, sync::CancellationToken, LocalExecutor};
///
/// let token = CancellationToken::new();
/// let stop = token.clone();
/// let outcome = LocalExecutor::new().run_until(future::race(
///     async {
///         stop.cancelled().await;
///         "stopped"
///     },
///     async {
///         token.cancel();
///         std::future::pending().await
///     },
/// ));
/// assert_eq!(outcome, "stopped");
/// ```
#[derive(Default, Clone)]
pub struct CancellationToken(Arc<Flag>);
impl CancellationToken {
    /// Create a token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Raise the signal and wake all current waiters. Returns true only to the
    /// caller that raised it.
    pub fn cancel(&self) -> bool {
        let batch = sticky_broadcast!(publish set_token(&self.0.cancelled),
            self.0.waiting.lock().unwrap().batch());
        let Some(batch) = batch else {
            return false;
        };
        wake_batch(batch.into_values());
        true
    }

    /// Whether the signal has been raised.
    ///
    /// This does not wait for other threads. If nothing else orders the calls, it can
    /// still be false for a moment after another thread has raised the signal.
    pub fn is_cancelled(&self) -> bool {
        read_token(&self.0.cancelled)
    }

    /// Wait until the signal is raised. Completes at once if it already was.
    /// Dropping the wait does not affect the signal or other waiters.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        WaitCancelled {
            flag: &self.0,
            ticket: None,
        }
        .await
    }
}

// A borrowed flag keeps its ticket map alive without another Arc. The
// registration and sticky recheck must stay under the same lock.
struct WaitCancelled<'a> {
    flag: &'a Flag,
    ticket: Option<Ticket>,
}
impl Future for WaitCancelled<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if let Some(ticket) = this.ticket {
            let queue = this.flag.waiting.lock().unwrap();
            if read_token(&this.flag.cancelled) {
                return Poll::Ready(());
            }
            if queue.wakes(ticket, cx.waker()) {
                return Poll::Pending;
            }
        }
        // A foreign clone can call back into the token. Retry the sticky
        // check after cloning, under the registration lock as before.
        let observer = cx.waker().clone();
        let (ready, retired) = {
            let mut queue = this.flag.waiting.lock().unwrap();
            sticky_broadcast!(listen read_token(&this.flag.cancelled),
                observer, queue.poll_retry(&mut this.ticket,observer,false))
        };
        crate::primitives::retire_observer(retired);
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
impl Drop for WaitCancelled<'_> {
    fn drop(&mut self) {
        if let Some(ticket) = verus_async::waiter::claim(&mut self.ticket) {
            let old = self.flag.waiting.lock().unwrap().remove(ticket);
            crate::primitives::retire_observer(old);
        }
    }
}

#[cfg(test)]
#[test]
fn cancellation_reuses_a_live_ticket_but_refreshes_a_changed_waker() {
    use std::{
        pin::pin,
        sync::atomic::AtomicUsize,
        task::{Wake, Waker},
    };
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    for replaced in [false, true] {
        let token = CancellationToken::new();
        let first = Arc::new(Count::default());
        let next = if replaced {
            Arc::new(Count::default())
        } else {
            first.clone()
        };
        let first_waker = Waker::from(first.clone());
        let next_waker = Waker::from(next.clone());
        let mut wait = pin!(token.cancelled());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&first_waker))
            .is_pending());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&next_waker))
            .is_pending());
        assert!(token.cancel());
        assert_eq!(next.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(
            first.0.load(std::sync::atomic::Ordering::Relaxed),
            usize::from(!replaced)
        );
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&next_waker))
            .is_ready());
    }
}
