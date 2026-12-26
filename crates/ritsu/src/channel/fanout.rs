//! Bounded broadcast and latest-value subscriptions. The mutex establishes
//! a single publication order across all producers. Each receiver has an
//! independent cursor. Snapshot handles never retain the collection lock.
use crate::{channel::SendError, primitives::DeferredEvent};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

include!("../primitives/version_steps.rs");
include!("fanout_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}
version_steps!(run);
fanout_steps!(run);

struct State<T> {
    history: VecDeque<Arc<T>>,
    revision: u64,
    receivers: usize,
    closed: bool,
}
struct Shared<T> {
    state: Mutex<State<T>>,
    limit: usize,
    watch: bool,
    changed: DeferredEvent,
}
struct Publisher<T>(Arc<Shared<T>>);
struct Cursor<T> {
    shared: Arc<Shared<T>>,
    seen: u64,
}

fn pair<T>(capacity: usize, initial: Option<T>) -> (Arc<Publisher<T>>, Cursor<T>) {
    assert!(capacity > 0, "fanout requires nonzero capacity");
    let watch = initial.is_some();
    let seen = u64::from(watch);
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            history: initial.into_iter().map(Arc::new).collect(),
            revision: seen,
            receivers: 1,
            closed: false,
        }),
        limit: capacity,
        watch,
        changed: DeferredEvent::default(),
    });
    let publisher = Arc::new(Publisher(shared.clone()));
    (publisher, Cursor { shared, seen })
}

impl<T> Publisher<T> {
    fn close(&self) -> bool {
        let mut state = self.0.state.lock().unwrap();
        if state.closed {
            return false;
        }
        state.closed = true;
        drop(state);
        self.0.changed.notify_guarded();
        true
    }

    fn send(&self, value: T) -> Result<usize, SendError<T>> {
        let mut state = self.0.state.lock().unwrap();
        let (next, closed, ok) = advance(state.revision, state.closed);
        if !ok || state.receivers == 0 {
            return Err(SendError(value));
        }
        let count = state.receivers;
        let evicted = append(&mut state.history, self.0.limit, Arc::new(value));
        state.revision = next;
        state.closed = closed;
        drop(state);
        self.0.changed.notify_guarded();
        drop(evicted);
        Ok(count)
    }

    fn subscribe(&self) -> Cursor<T> {
        let shared = self.0.clone();
        let mut state = shared.state.lock().unwrap();
        state.receivers += 1;
        let seen = state.revision;
        drop(state);
        Cursor { shared, seen }
    }
}
impl<T> Drop for Publisher<T> {
    fn drop(&mut self) {
        self.close();
    }
}
impl<T> Clone for Cursor<T> {
    fn clone(&self) -> Self {
        let shared = self.shared.clone();
        shared.state.lock().unwrap().receivers += 1;
        Self {
            shared,
            seen: self.seen,
        }
    }
}
impl<T> Drop for Cursor<T> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        state.receivers -= 1;
        if state.receivers == 0 && !self.shared.watch {
            let old = std::mem::take(&mut state.history);
            drop(state);
            drop(old);
        }
    }
}

impl<T> Cursor<T> {
    fn check(shared: &Shared<T>, seen: &mut u64) -> Option<Result<Arc<T>, broadcast::RecvError>> {
        let state = shared.state.lock().unwrap();
        if shared.watch {
            return observe(state.revision, state.closed, seen).map(|revision| match revision {
                Some(_) => Ok(state.history.back().unwrap().clone()),
                None => Err(broadcast::RecvError::Closed),
            });
        }
        match locate(state.revision, state.history.len(), state.closed, seen) {
            Position::Wait => None,
            Position::Closed => Some(Err(broadcast::RecvError::Closed)),
            Position::Lagged(n) => Some(Err(broadcast::RecvError::Lagged(n))),
            Position::Index(index) => Some(Ok(state.history[index].clone())),
        }
    }

    async fn recv(&mut self) -> Result<Arc<T>, broadcast::RecvError> {
        crate::coop::checkpoint().await;
        loop {
            if let Some(value) = Self::check(&self.shared, &mut self.seen) {
                return value;
            }
            let wait = self.shared.changed.listen();
            if let Some(value) = Self::check(&self.shared, &mut self.seen) {
                return value;
            }
            wait.await;
        }
    }
}

macro_rules! endpoints {
    () => {
        pub struct Sender<T>(Arc<Publisher<T>>);
        pub struct Receiver<T>(Cursor<T>);
        impl<T> Clone for Sender<T> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> Clone for Receiver<T> {
            /// Copy the current cursor. Later reads advance independently.
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> Sender<T> {
            /// Return the receiver count at commit or return the unsent
            /// payload when closed or currently without any receivers.
            pub fn send(&self, value: T) -> Result<usize, SendError<T>> {
                self.0.send(value)
            }
            /// Start at the latest revision. Earlier values are already seen.
            pub fn subscribe(&self) -> Receiver<T> {
                Receiver(self.0.subscribe())
            }
            /// Seal the channel. Current receivers may drain unseen values.
            pub fn close(&self) -> bool {
                self.0.close()
            }
            pub fn receiver_count(&self) -> usize {
                let publisher = self.0.as_ref();
                publisher.0.state.lock().unwrap().receivers
            }
        }
    };
}

/// A bounded, ordered history shared by receivers. Slow receivers report
/// the precise lag before resuming at the oldest still retained payload.
pub mod broadcast {
    use super::*;
    endpoints!();

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RecvError {
        Lagged(u64),
        Closed,
    }
    impl std::fmt::Display for RecvError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Lagged(n) => write!(f, "missed {n} broadcast messages"),
                Self::Closed => f.write_str("broadcast closed"),
            }
        }
    }
    impl std::error::Error for RecvError {}
    pub fn channel<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = pair(capacity, None);
        (Sender(tx), Receiver(rx))
    }
    impl<T> Receiver<T> {
        /// None means open and caught up.
        pub fn try_recv(&mut self) -> Option<Result<Arc<T>, RecvError>> {
            Cursor::check(&self.0.shared, &mut self.0.seen)
        }
        /// Dropping a pending receive leaves its cursor unchanged.
        pub async fn recv(&mut self) -> Result<Arc<T>, RecvError> {
            self.0.recv().await
        }
    }
}

/// Latest-value subscriptions. Updates between observations coalesce.
pub mod watch {
    use super::*;
    endpoints!();
    pub fn channel<T>(initial: T) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = pair(1, Some(initial));
        (Sender(tx), Receiver(rx))
    }
    impl<T> Receiver<T> {
        /// Read without advancing the change cursor.
        pub fn latest(&self) -> Arc<T> {
            self.0
                .shared
                .state
                .lock()
                .unwrap()
                .history
                .back()
                .unwrap()
                .clone()
        }
        /// Return the newest unseen snapshot or None after the final revision.
        pub async fn changed(&mut self) -> Option<Arc<T>> {
            match self.0.recv().await {
                Ok(value) => Some(value),
                Err(broadcast::RecvError::Closed) => None,
                Err(broadcast::RecvError::Lagged(_)) => unreachable!("a watch cursor coalesces"),
            }
        }
    }
}
