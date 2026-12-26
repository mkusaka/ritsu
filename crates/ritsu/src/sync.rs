//! Asynchronous synchronization independent of the calling executor.
pub use crate::channel::{
    bounded, broadcast, mpmc, mpsc, rendezvous, spsc, unbounded, watch, Receiver, RecvError,
    SendError, Sender, TryRecvError, TrySendError,
};
pub use crate::primitives::{
    AtomicWaker, AutoResetEvent, Event, ManualResetEvent, Notify, OwnedPermit, Semaphore,
    VersionedEvent, WaitQueue,
};
mod initialization;
pub use initialization::{Condvar, OnceCell, OnceLock};
mod phaser;
pub use phaser::{Party, Phaser};
mod groups;
pub(crate) use groups::InlineLatch;
pub use groups::{Barrier, BarrierWaitResult, CountdownLatch, WaitGroup, Worker};
mod locks;
pub use locks::{Lock, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::primitives::{wake_batch, RegisteredTickets, Ticket};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex as Cell,
    },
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

/// A sticky, shareable signal. Cancellation never interrupts a running poll.
#[derive(Default, Clone)]
pub struct CancellationToken(Arc<Flag>);
impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true only to the caller that performed the transition.
    pub fn cancel(&self) -> bool {
        let batch = sticky_broadcast!(publish set_token(&self.0.cancelled),
            self.0.waiting.lock().unwrap().batch());
        let Some(batch) = batch else {
            return false;
        };
        wake_batch(batch.into_values());
        true
    }

    pub fn is_cancelled(&self) -> bool {
        read_token(&self.0.cancelled)
    }

    /// Existing and future callers all observe cancellation. Dropping the
    /// wait unregisters this listener without consuming the signal.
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
        let observer = cx.waker().clone();
        let (ready, retired) = {
            let mut queue = this.flag.waiting.lock().unwrap();
            sticky_broadcast!(listen read_token(&this.flag.cancelled),
                observer, queue.poll_retry(&mut this.ticket,observer,false))
        };
        drop(retired);
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
impl Drop for WaitCancelled<'_> {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket {
            let old = self.flag.waiting.lock().unwrap().remove(ticket);
            crate::primitives::retire_observer(old);
        }
    }
}
