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

mod signals;
pub use signals::{Notified, Notify, Parker, Unparker};

include!("permit_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
permit_steps!(rust_items);

// An outstanding ticket absent from the map has already been granted.
// Monotonic tickets avoid ABA between a grant and its eventual observation.
type Ticket = u128;

#[derive(Default)]
struct WaitQueue {
    next: Ticket,
    pending: BTreeMap<Ticket, Option<Waker>>,
}

impl WaitQueue {
    fn insert(&mut self, waker: Option<Waker>) -> Ticket {
        let ticket = self.next;
        self.next = ticket.checked_add(1).expect("waiter identity exhausted");
        self.pending.insert(ticket, waker);
        ticket
    }
}

/// A broadcast reaches all existing listeners. It stores no credit for later listeners.
#[derive(Clone, Default)]
pub struct Event(Arc<Mutex<WaitQueue>>);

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

    /// Mark every current listener ready and return their count.
    pub fn notify_all(&self) -> usize {
        let batch = std::mem::take(&mut self.0.lock().unwrap().pending);
        let count = batch.len();
        for waker in batch.into_values().flatten() {
            waker.wake();
        }
        count
    }
}

/// Dropping a pending listener unregisters it.
#[must_use]
pub struct Listener {
    queue: Arc<Mutex<WaitQueue>>,
    ticket: Ticket,
}

impl Future for Listener {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let next = cx.waker().clone();
        let mut queue = self.queue.lock().unwrap();
        if let Some(waiter) = queue.pending.get_mut(&self.ticket) {
            let old = waiter.replace(next);
            drop(queue);
            drop(old);
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let old = self.queue.lock().unwrap().pending.remove(&self.ticket);
        drop(old);
    }
}

struct Pool {
    coalesce: bool,
    free: usize,
    queue: WaitQueue,
}

type Shared = Arc<Mutex<Pool>>;

fn release(pool: &Shared) {
    let mut state = pool.lock().unwrap();
    // Notify retains at most one unused signal. Semaphores never coalesce.
    if state.coalesce && state.free != 0 {
        return;
    }
    let (free, handoff) = release_credit(state.free, !state.queue.pending.is_empty());
    state.free = free;
    if handoff {
        let (_, waker) = state.queue.pending.pop_first().unwrap();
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
            queue: WaitQueue::default(),
        })))
    }

    /// Excludes grants whose recipients have yet to poll again.
    pub fn available_permits(&self) -> usize {
        self.0.lock().unwrap().free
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
    fn poll_grant(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Shared> {
        let this = self.get_mut();
        let next = cx.waker().clone();
        let mut state = this
            .pool
            .as_ref()
            .expect("completed acquisition")
            .lock()
            .unwrap();
        if let Some(ticket) = this.ticket {
            if let Some(waiter) = state.queue.pending.get_mut(&ticket) {
                let old = waiter.replace(next);
                drop(state);
                drop(old);
                return Poll::Pending;
            }
            // Already removed by release(), which reserved the credit for us.
        } else if state.free > 0 {
            state.free -= 1;
        } else {
            this.ticket = Some(state.queue.insert(Some(next)));
            return Poll::Pending;
        }
        drop(state);
        Poll::Ready(this.pool.take().unwrap())
    }
}

impl Drop for Acquire {
    fn drop(&mut self) {
        if let (Some(pool), Some(ticket)) = (&self.pool, self.ticket) {
            let removed = pool.lock().unwrap().queue.pending.remove(&ticket);
            if removed.is_none() {
                release(pool);
            }
        }
    }
}
