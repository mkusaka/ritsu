//! Executor-independent broadcast events and a fixed-capacity FIFO semaphore.
//! The queue mutex protects registration and transfer. Waker callbacks, including
//! replacement and destruction, run after releasing the mutex.
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

mod registration;
mod reset;
mod signals;
mod versioned;
pub use registration::{AtomicWaker, WaitQueue};
pub use reset::{ManualResetEvent, ManualWait};
pub use signals::{AutoResetEvent, Notified, Notify, Parker, Unparker};
pub use versioned::{VersionListener, VersionedEvent};

include!("permit_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
permit_steps!(rust_items);
include!("primitives/wait_steps.rs");
macro_rules! wait_items {
    (fn $name:ident $args:tt -> $ty:ty $body:block fn $other:ident $p:tt -> $out:ty $transfer:block) => {
        fn $name $args -> $ty $body
        pub(crate) fn $other $p -> $out $transfer
    };
}
wait_steps!(wait_items);
ticket_map!(rust_items);
include!("primitives/grant_steps.rs");
grant_steps!(rust_items);
include!("primitives/listener_steps.rs");
listener_steps!(rust_items);
include!("primitives/subscription_steps.rs");
subscription_steps!(rust_items);
include!("primitives/reset_steps.rs");
reset_steps!(rust_items);
include!("primitives/mutex_steps.rs");
macro_rules! mutex_items {
    ($($i:item)*) => { $(#[inline] $i)* };
}
mutex_steps!(mutex_items);

pub(crate) fn try_lock_slot<T>(slot: &mut Option<T>, reserved: bool) -> Option<T> {
    take_unreserved(slot, reserved)
}

// An outstanding ticket absent from the map has already been granted.
// Monotonic tickets avoid ABA between a grant and its eventual observation.
pub(crate) type Ticket = u128;

#[derive(Default)]
pub(crate) struct Tickets {
    next: Ticket,
    pending: BTreeMap<Ticket, Option<Waker>>,
}

impl Tickets {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(crate) fn insert(&mut self, waker: Option<Waker>) -> Ticket {
        book(&mut self.pending, &mut self.next, waker)
    }

    pub(crate) fn subscribe(&mut self, ticket: &mut Option<Ticket>, waker: Waker) {
        subscribe(&mut self.pending, &mut self.next, ticket, Some(waker));
    }

    pub(crate) fn abandon(&mut self, ticket: &mut Option<Ticket>) -> (Option<Option<Waker>>, bool) {
        abandon(&mut self.pending, ticket)
    }

    pub(crate) fn select_lock(&mut self, reserved: &mut bool) -> Option<Waker> {
        select_lock(&mut self.pending, reserved).and_then(|(_, w)| w)
    }

    pub(crate) fn poll_lock<T>(
        &mut self,
        slot: &mut Option<T>,
        reserved: &mut bool,
        ticket: &mut Option<Ticket>,
        wake: Waker,
    ) -> (Option<T>, Option<Waker>) {
        let (value, old) = poll_lock(
            slot,
            reserved,
            &mut self.pending,
            &mut self.next,
            ticket,
            Some(wake),
        );
        (value, old.flatten())
    }

    pub(crate) fn cancel_lock(
        &mut self,
        reserved: &mut bool,
        ticket: &mut Option<Ticket>,
    ) -> (Option<Waker>, Option<Waker>) {
        let (removed, next) = cancel_lock(&mut self.pending, reserved, ticket);
        (removed.flatten(), next.and_then(|(_, w)| w))
    }

    pub(crate) fn poll_retry(
        &mut self,
        ticket: &mut Option<Ticket>,
        next: Waker,
        ready: bool,
    ) -> (bool, Option<Option<Waker>>) {
        poll_retry(&mut self.pending, &mut self.next, ticket, Some(next), ready)
    }

    pub(crate) fn update(
        &mut self,
        ticket: Ticket,
        next: Waker,
    ) -> Result<Option<Waker>, Option<Waker>> {
        refresh(&mut self.pending, ticket, Some(next))
    }

    pub(crate) fn remove(&mut self, ticket: Ticket) -> Option<Option<Waker>> {
        withdraw(&mut self.pending, ticket)
    }

    #[inline]
    pub(crate) fn select(&mut self) -> Option<(Ticket, Option<Waker>)> {
        if self.is_empty() {
            return None;
        }
        extract(&mut self.pending)
    }

    pub(crate) fn batch(&mut self) -> BTreeMap<Ticket, Option<Waker>> {
        detach(&mut self.pending)
    }
}

/// A broadcast reaches all existing listeners. It stores no credit for later listeners.
#[derive(Clone, Default)]
pub struct Event(Arc<Mutex<Tickets>>);

impl Event {
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribe immediately, even before the first poll.
    pub fn listen(&self) -> Listener {
        let ticket = self.0.lock().unwrap().insert(None);
        Listener {
            queue: self.0.clone(),
            ticket,
        }
    }

    // Shared driver threads must still visit other listeners if a callback unwinds.
    pub(crate) fn notify_guarded(&self) -> usize {
        let batch = self.0.lock().unwrap().batch();
        let count = batch.len();
        for waker in batch.into_values().flatten() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker.wake()));
        }
        count
    }

    /// Mark every current listener ready and return their count.
    /// If a wake panics, finish the batch and resume the first panic.
    pub fn notify_all(&self) -> usize {
        let batch = self.0.lock().unwrap().batch();
        let count = batch.len();
        wake_batch(batch.into_values().flatten());
        count
    }
}

// Drain a detached batch even if one callback unwinds.
pub(crate) fn wake_batch(observers: impl IntoIterator<Item = Waker>) {
    let mut failure = None;
    for waker in observers {
        if let Err(payload) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker.wake()))
        {
            failure.get_or_insert(payload);
        }
    }
    if let Some(payload) = failure {
        std::panic::resume_unwind(payload);
    }
}

/// Dropping a pending listener unregisters it.
#[must_use]
pub struct Listener {
    queue: Arc<Mutex<Tickets>>,
    ticket: Ticket,
}

impl Future for Listener {
    type Output = ();

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if !listening(this.ticket) {
            return Poll::Ready(());
        }
        let next = cx.waker().clone();
        let mut queue = this.queue.lock().unwrap();
        let replacement = poll_listener(&mut queue.pending, &mut this.ticket, Some(next));
        drop(queue);
        if replacement.is_ok() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if listening(self.ticket) {
            let old = self.queue.lock().unwrap().remove(self.ticket);
            drop(old);
        }
    }
}

struct Pool {
    coalesce: bool,
    free: usize,
    queue: Tickets,
}

type Shared = Arc<Mutex<Pool>>;

#[inline]
fn release(pool: &Shared) {
    let mut state = pool.lock().unwrap();
    // Notify retains at most one unused signal. Semaphores never coalesce.
    if merge_signal(state.coalesce, state.free) {
        return;
    }
    let (free, handoff) = release_credit(state.free, !state.queue.pending.is_empty());
    state.free = free;
    if handoff {
        let (_, waker) = state.queue.select().unwrap();
        drop(state);
        waker.unwrap().wake();
    }
}

/// Fixed capacity shared by all clones. FIFO order starts at the first pending poll.
#[derive(Clone)]
pub struct Semaphore(Shared);

impl Semaphore {
    pub fn new(permits: usize) -> Self {
        Self(Arc::new(Mutex::new(Pool {
            coalesce: false,
            free: permits,
            queue: Tickets::default(),
        })))
    }

    /// Excludes grants whose recipients have yet to poll again.
    pub fn available_permits(&self) -> usize {
        self.0.lock().unwrap().free
    }

    pub fn try_acquire_arc(&self) -> Option<OwnedPermit> {
        self.try_acquire()
    }
    pub fn acquire_arc(&self) -> Acquire {
        self.acquire()
    }

    pub fn try_acquire(&self) -> Option<OwnedPermit> {
        let mut state = self.0.lock().unwrap();
        state.free = state.free.checked_sub(1)?;
        Some(OwnedPermit(self.0.clone()))
    }

    pub fn acquire(&self) -> Acquire {
        Acquire {
            pool: Some(self.0.clone()),
            ticket: None,
        }
    }
}

/// Returning a permit transfers it directly to the oldest queued acquisition.
#[must_use]
pub struct OwnedPermit(Shared);

impl Drop for OwnedPermit {
    fn drop(&mut self) {
        release(&self.0);
    }
}

/// Cancellation removes a pending request or forwards an unobserved grant.
#[must_use]
pub struct Acquire {
    pool: Option<Shared>,
    ticket: Option<Ticket>,
}

impl Future for Acquire {
    type Output = OwnedPermit;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<OwnedPermit> {
        self.poll_grant(cx).map(OwnedPermit)
    }
}

impl Acquire {
    #[inline]
    fn poll_grant(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Shared> {
        let this = self.get_mut();
        if this.ticket.is_none() {
            let mut state = this
                .pool
                .as_ref()
                .expect("completed acquisition")
                .lock()
                .unwrap();
            if take_signal(&mut state.free) {
                drop(state);
                return Poll::Ready(this.pool.take().unwrap());
            }
        }
        let next = cx.waker().clone();
        let mut state = this
            .pool
            .as_ref()
            .expect("completed acquisition")
            .lock()
            .unwrap();
        if let Some(ticket) = this.ticket {
            let replaced = state.queue.update(ticket, next);
            drop(state);
            // A missing ticket was already selected. Release the unused
            // or replaced waker only after releasing the queue lock.
            if replaced.is_ok() {
                return Poll::Pending;
            }
            drop(replaced);
            return Poll::Ready(this.pool.take().unwrap());
        } else if !take_signal(&mut state.free) {
            state.queue.subscribe(&mut this.ticket, next);
            return Poll::Pending;
        }
        drop(state);
        Poll::Ready(this.pool.take().unwrap())
    }
}

impl Drop for Acquire {
    fn drop(&mut self) {
        if let (Some(pool), Some(_)) = (&self.pool, self.ticket) {
            let (removed, transfer) = pool.lock().unwrap().queue.abandon(&mut self.ticket);
            drop(removed);
            if transfer {
                release(pool);
            }
        }
    }
}
