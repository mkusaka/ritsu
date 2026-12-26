//! FIFO handoff with explicit closure and cancellation-safe waits.
//! Single-side endpoints require exclusive access and cannot be cloned.
use crate::primitives::Event;
use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Condvar, Mutex},
};

include!("channel_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
channel_steps!(rust_items);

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
    readers: bool,
    writers: bool,
}
struct Shared<T> {
    state: Mutex<State<T>>,
    limit: usize,
    readable: Event,
    writable: Event,
    available: Condvar,
}
impl<T> Shared<T> {
    fn close(&self, discard: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let changed = seal(&mut state.closed);
        // A previously sealed channel still owns the buffered payloads.
        let discarded = discard.then(|| std::mem::take(&mut state.queue));
        drop(state);
        if changed {
            self.available.notify_all();
            self.readable.notify_all();
            self.writable.notify_all();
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
            readers: false,
            writers: false,
        }),
        limit,
        readable: Event::new(),
        writable: Event::new(),
        available: Condvar::new(),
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

impl<T> Sender<T> {
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let shared = self.shared();
        let mut state = shared.state.lock().unwrap();
        let closed = state.closed;
        commit(&mut state.queue, closed, shared.limit, value)?;
        let sleeping = state.sleepers > 0;
        let readers = std::mem::take(&mut state.readers);
        drop(state);
        if sleeping {
            shared.available.notify_one();
        }
        if readers {
            shared.readable.notify_all();
        }
        Ok(())
    }
    /// Cancelling a pending send discards its uncommitted value.
    pub async fn send(&self, mut value: T) -> Result<(), SendError<T>> {
        crate::coop::checkpoint().await;
        let mut listener = None;
        loop {
            value = match self.try_send(value) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Closed(v)) => return Err(SendError(v)),
                Err(TrySendError::Full(v)) => v,
            };
            if let Some(wait) = listener.take() {
                wait.await;
            } else {
                // Mark the subscription under the queue lock, then retry
                // before sleeping. A cancelled subscription can leave a
                // redundant broadcast, never a missed one.
                let shared = self.shared();
                let mut state = shared.state.lock().unwrap();
                state.writers = true;
                listener = Some(shared.writable.listen());
            }
        }
    }
}
impl<T> Receiver<T> {
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let shared = self.shared();
        let mut state = shared.state.lock().unwrap();
        let closed = state.closed;
        let value = consume(&mut state.queue, closed)?;
        let writers = std::mem::take(&mut state.writers);
        drop(state);
        if writers {
            shared.writable.notify_all();
        }
        Ok(value)
    }
    /// Cancelling a receive before Ready consumes nothing.
    pub async fn recv(&self) -> Result<T, RecvError> {
        crate::coop::checkpoint().await;
        let mut listener = None;
        loop {
            match self.try_recv() {
                Ok(value) => return Ok(value),
                Err(TryRecvError::Closed) => return Err(RecvError),
                Err(TryRecvError::Empty) => {}
            }
            if let Some(wait) = listener.take() {
                wait.await;
            } else {
                // Mark the subscription under the queue lock, then retry
                // before sleeping. A cancelled subscription can leave a
                // redundant broadcast, never a missed one.
                let shared = self.shared();
                let mut state = shared.state.lock().unwrap();
                state.readers = true;
                listener = Some(shared.readable.listen());
            }
        }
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
        let closed = state.closed;
        let value = consume(&mut state.queue, closed).map_err(|_| RecvError)?;
        let writers = std::mem::take(&mut state.writers);
        drop(state);
        if writers {
            shared.writable.notify_all();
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
