//! FIFO handoff with explicit closure and cancellation-safe waits.
//! Single-side endpoints require exclusive access and cannot be cloned.
pub mod actor;
mod fanout;
pub mod pipe;
pub mod priority;
pub mod rendezvous;
use crate::primitives::{wake_batch, Ticket, Tickets};
pub use fanout::{broadcast, watch};
use std::task::{Poll, Waker};
use std::{
    collections::VecDeque,
    fmt,
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc, Condvar, Mutex,
    },
};

include!("channel_hint.rs");
include!("channel_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
channel_steps!(rust_items);
include!("writer_steps.rs");
writer_steps!(rust_items);
include!("retry_steps.rs");
include!("retry_cut.rs");
retry_steps!(rust_items);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecvError;

#[derive(Debug, PartialEq, Eq)]
pub struct SendError<T>(pub T);

impl<T> TrySendError<T> {
    pub fn into_inner(self) -> T {
        match self {
            Self::Closed(v) | Self::Full(v) => v,
        }
    }
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed(_))
    }
    pub fn is_full(&self) -> bool {
        matches!(self, Self::Full(_))
    }
}
impl TryRecvError {
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}
impl<T> SendError<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

macro_rules! message {
    ($name:ident $(<$t:ident>)?, $text:expr) => {
        impl $(<$t>)? fmt::Display for $name $(<$t>)? {
            fn fmt(&self, f:&mut fmt::Formatter<'_>) -> fmt::Result { f.write_str($text) }
        }
        impl $(<$t: fmt::Debug>)? std::error::Error for $name $(<$t>)? {}
    }
}
message!(RecvError, "channel closed");
message!(SendError<T>, "channel closed");
message!(TryRecvError, "channel empty or closed");
message!(TrySendError<T>, "channel full or closed");

struct State<T> {
    queue: VecDeque<T>,
    closed: bool,
    sleepers: usize,
    readers: Tickets,
    writers: Tickets,
}
struct Shared<T> {
    state: Mutex<State<T>>,
    limit: usize,
    available: Condvar,
    hint: Hint,
}
impl<T> Shared<T> {
    fn close(&self, discard: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let changed = seal(&mut state.closed);
        // A previously sealed channel still owns the buffered payloads.
        let discarded = discard.then(|| std::mem::take(&mut state.queue));
        let readers = state.readers.batch();
        let writers = state.writers.batch();
        drop(state);
        if changed {
            self.available.notify_all();
            wake_batch(readers.into_values().chain(writers.into_values()).flatten());
        }
        drop(discarded);
        changed
    }
}
struct Producers<T>(Arc<Shared<T>>);
struct Consumers<T>(Arc<Shared<T>>);
impl<T> Drop for Producers<T> {
    fn drop(&mut self) {
        self.0.close(false);
    }
}
impl<T> Drop for Consumers<T> {
    fn drop(&mut self) {
        self.0.close(true);
    }
}

pub struct Sender<T>(Arc<Producers<T>>);
pub struct Receiver<T>(Arc<Consumers<T>>);
macro_rules! common {
    ($endpoint:ident) => {
        impl<T> Clone for $endpoint<T> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> $endpoint<T> {
            fn shared(&self) -> &Shared<T> {
                &self.0.as_ref().0
            }
            /// Stop admission and preserve all accepted values for draining.
            pub fn close(&self) -> bool {
                self.shared().close(false)
            }
            pub fn is_closed(&self) -> bool {
                self.shared().state.lock().unwrap().closed
            }
            pub fn len(&self) -> usize {
                self.shared().state.lock().unwrap().queue.len()
            }
            pub fn is_empty(&self) -> bool {
                self.len() == 0
            }
            pub fn is_full(&self) -> bool {
                self.len() == self.shared().limit
            }
            pub fn capacity(&self) -> Option<usize> {
                (self.shared().limit != usize::MAX).then_some(self.shared().limit)
            }
        }
    };
}
common!(Sender);
common!(Receiver);

fn pair<T>(limit: usize) -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: VecDeque::new(),
            closed: false,
            sleepers: 0,
            readers: Tickets::default(),
            writers: Tickets::default(),
        }),
        limit,
        available: Condvar::new(),
        hint: Hint::default(),
    });
    (
        Sender(Arc::new(Producers(shared.clone()))),
        Receiver(Arc::new(Consumers(shared))),
    )
}
/// Multi-producer, multi-consumer. Zero capacity is reserved for rendezvous.
pub fn bounded<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(
        capacity > 0 && capacity < usize::MAX,
        "invalid bounded capacity"
    );
    pair(capacity)
}
pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
    pair(usize::MAX)
}

// Each successful transfer wakes at most one asynchronous peer. A ticket
// removed by the peer carries a retry opportunity, never ownership of data.
// Cancelling it must forward the wake while the condition still holds.
struct Subscription<'a, T> {
    shared: &'a Shared<T>,
    sending: bool,
    ticket: Option<Ticket>,
}
impl<T> Subscription<'_, T> {
    fn queue<'s>(&self, state: &'s mut State<T>) -> &'s mut Tickets {
        if self.sending {
            &mut state.writers
        } else {
            &mut state.readers
        }
    }
    fn ready(&self, state: &State<T>) -> bool {
        retry_ready(
            self.sending,
            state.closed,
            state.queue.len(),
            self.shared.limit,
        )
    }
    // The operation is an internal queue mutation. Consuming a selected
    // retry and committing the payload share one critical section.
    async fn retry<R>(&mut self, operation: impl FnOnce(&mut State<T>) -> R) -> R {
        let mut operation = Some(operation);
        std::future::poll_fn(|cx| {
            let wake = cx.waker().clone();
            if self.ticket.is_none() && self.shared.limit == 1 {
                self.shared.hint.probe(self.sending);
            }
            // A stale hint cannot skip registration or claim readiness.
            let mut state = self.shared.state.lock().unwrap();
            let ready = self.ready(&state);
            let (result, old) = retry_cut!(
                self.queue(&mut state)
                    .poll_retry(&mut self.ticket, wake, ready),
                operation.take().unwrap()(&mut state)
            );
            drop(state);
            drop(old);
            match result {
                Some(result) => Poll::Ready(result),
                None => Poll::Pending,
            }
        })
        .await
    }
}
fn select(queue: &mut Tickets) -> Option<Waker> {
    queue.select().and_then(|(_, wake)| wake)
}
impl<T> Drop for Subscription<'_, T> {
    fn drop(&mut self) {
        if self.ticket.is_none() {
            return;
        }
        let mut state = self.shared.state.lock().unwrap();
        let (old, _) = self.queue(&mut state).abandon(&mut self.ticket);
        let forward = if transfer_retry(old.is_some(), self.ready(&state)) {
            select(self.queue(&mut state))
        } else {
            None
        };
        drop(state);
        drop(old);
        if let Some(wake) = forward {
            crate::primitives::wake_selected(wake)
        }
    }
}

struct WakeSet {
    sleeping: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl WakeSet {
    #[inline]
    fn deliver(self, available: &Condvar) {
        if self.sleeping {
            available.notify_one();
        }
        match (self.writer, self.reader) {
            (Some(first), Some(second)) => wake_batch([first, second]),
            (Some(wake), None) | (None, Some(wake)) => wake.wake(),
            (None, None) => {}
        }
    }
}

impl<T> Shared<T> {
    #[inline]
    fn push(
        &self,
        state: &mut State<T>,
        value: T,
        waited: bool,
    ) -> Result<WakeSet, TrySendError<T>> {
        commit(&mut state.queue, state.closed, self.limit, value)?;
        if self.limit == 1 {
            self.hint.publish(true);
        }
        let reader = select(&mut state.readers);
        let writer = if pass_writer(waited, state.queue.len(), self.limit) {
            select(&mut state.writers)
        } else {
            None
        };
        Ok(WakeSet {
            sleeping: state.sleepers > 0,
            reader,
            writer,
        })
    }

    #[inline]
    fn pop(&self, state: &mut State<T>) -> Result<(T, Option<Waker>), TryRecvError> {
        let before = state.queue.len();
        let value = consume(&mut state.queue, state.closed)?;
        if self.limit == 1 {
            self.hint.publish(false);
        }
        let writer = if start_writer(before, self.limit) {
            select(&mut state.writers)
        } else {
            None
        };
        Ok((value, writer))
    }
}

impl<T> Sender<T> {
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let shared = self.shared();
        let wake = shared.push(&mut shared.state.lock().unwrap(), value, false)?;
        wake.deliver(&shared.available);
        Ok(())
    }

    /// Cancelling a pending send discards its uncommitted value.
    pub async fn send(&self, value: T) -> Result<(), SendError<T>> {
        crate::coop::checkpoint().await;
        let value = match self.try_send(value) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Closed(value)) => return Err(SendError(value)),
            Err(TrySendError::Full(value)) => value,
        };
        let shared = self.shared();
        let wake = Subscription {
            shared,
            sending: true,
            ticket: None,
        }
        .retry(|state| shared.push(state, value, true))
        .await
        .map_err(|err| match err {
            TrySendError::Closed(value) => SendError(value),
            TrySendError::Full(_) => unreachable!("writer rechecked under the same lock"),
        })?;
        wake.deliver(&shared.available);
        Ok(())
    }
}
impl<T> Receiver<T> {
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let shared = self.shared();
        let (value, writer) = shared.pop(&mut shared.state.lock().unwrap())?;
        if let Some(wake) = writer {
            wake.wake();
        }
        Ok(value)
    }
    /// Cancelling a receive before Ready consumes nothing.
    pub async fn recv(&self) -> Result<T, RecvError> {
        crate::coop::checkpoint().await;
        match self.try_recv() {
            Ok(value) => return Ok(value),
            Err(TryRecvError::Closed) => return Err(RecvError),
            Err(TryRecvError::Empty) => {}
        }
        let shared = self.shared();
        let (value, writer) = Subscription {
            shared,
            sending: false,
            ticket: None,
        }
        .retry(|state| shared.pop(state))
        .await
        .map_err(|err| match err {
            TryRecvError::Closed => RecvError,
            TryRecvError::Empty => unreachable!("reader rechecked under the same lock"),
        })?;
        if let Some(wake) = writer {
            wake.wake();
        }
        Ok(value)
    }
    /// For dedicated blocking workers. Never call from a cooperative poll.
    pub fn recv_blocking(&self) -> Result<T, RecvError> {
        let shared = self.shared();
        let mut state = shared.state.lock().unwrap();
        while !state.closed && state.queue.is_empty() {
            state.sleepers += 1;
            state = shared.available.wait(state).unwrap();
            state.sleepers -= 1;
        }
        let (value, writer) = shared.pop(&mut state).map_err(|_| RecvError)?;
        drop(state);
        if let Some(wake) = writer {
            wake.wake();
        }
        Ok(value)
    }
}

pub struct SingleSender<T>(Sender<T>);
pub struct SingleReceiver<T>(Receiver<T>);
impl<T> SingleSender<T> {
    pub fn try_send(&mut self, value: T) -> Result<(), TrySendError<T>> {
        self.0.try_send(value)
    }
    pub async fn send(&mut self, value: T) -> Result<(), SendError<T>> {
        self.0.send(value).await
    }
    pub fn close(&self) -> bool {
        self.0.close()
    }
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}
impl<T> SingleReceiver<T> {
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.0.try_recv()
    }
    pub async fn recv(&mut self) -> Result<T, RecvError> {
        self.0.recv().await
    }
    pub fn recv_blocking(&mut self) -> Result<T, RecvError> {
        self.0.recv_blocking()
    }
    pub fn close(&self) -> bool {
        self.0.close()
    }
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}
pub mod spsc {
    pub use super::{SingleReceiver as Receiver, SingleSender as Sender};
    pub fn bounded<T>(n: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::bounded(n);
        (Sender(tx), Receiver(rx))
    }
    pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::unbounded();
        (Sender(tx), Receiver(rx))
    }
}
pub mod mpsc {
    pub use super::{Sender, SingleReceiver as Receiver};
    pub fn bounded<T>(n: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::bounded(n);
        (tx, Receiver(rx))
    }
    pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::unbounded();
        (tx, Receiver(rx))
    }
}
pub mod mpmc {
    pub use super::{bounded, unbounded, Receiver, Sender};
}

#[cfg(all(target_os = "linux", feature = "uring"))]
mod batch {
    use super::*;
    include!("batch_steps.rs");
    batch_steps!(rust_items);
    impl<T> Receiver<T> {
        /// The ring worker exchanges two bounded queues. No user callback or
        /// payload drop runs while holding the queue lock.
        pub(crate) fn recv_batch(&self, out: &mut VecDeque<T>) -> Result<(), RecvError> {
            assert!(out.is_empty());
            let shared = self.shared();
            let mut state = shared.state.lock().unwrap();
            while !state.closed && state.queue.is_empty() {
                state.sleepers += 1;
                state = shared.available.wait(state).unwrap();
                state.sleepers -= 1;
            }
            let before = state.queue.len();
            if !detach_batch(&mut state.queue, out) {
                return Err(RecvError);
            }
            if shared.limit == 1 {
                shared.hint.publish(false);
            }
            let writer = if start_writer(before, shared.limit) {
                select(&mut state.writers)
            } else {
                None
            };
            drop(state);
            if let Some(wake) = writer {
                wake.wake();
            }
            Ok(())
        }
    }
}
