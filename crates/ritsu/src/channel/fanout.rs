//! Bounded broadcast and latest-value subscriptions. The mutex establishes
//! a single publication order across all producers. Each receiver has an
//! independent cursor. Snapshot handles never retain the collection lock.
mod update;

use crate::primitives::version_steps::{advance, observe};
use crate::sys::sync::Mutex;
use crate::{channel::SendError, primitives::DeferredEvent};
use std::{collections::VecDeque, sync::Arc};

include!("fanout_steps.rs");

struct State<T> {
    // For broadcast, each cursor occupies one boundary. The first bucket
    // counts readers awaiting the oldest value (including lagged readers).
    // Each value stores the count immediately after it. Sending appends
    // a zero count, so even a large fanout needs no scan of receivers.
    first: usize,
    history: VecDeque<(Arc<T>, usize)>,
    revision: u64,
    receivers: usize,
    closed: bool,
}
impl<T> State<T> {
    fn boundary(&mut self, index: usize) -> &mut usize {
        if index == 0 {
            &mut self.first
        } else {
            &mut self.history[index - 1].1
        }
    }

    fn retire(&mut self) -> Option<Arc<T>> {
        release_front(&mut self.history, &mut self.first)
    }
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
            first: usize::from(!watch),
            history: initial.into_iter().map(|v| (Arc::new(v), 0)).collect(),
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
        // A single-entry history never needs the allocator's default
        // four-element growth. Keep empty broadcasts allocation-lazy.
        if self.0.limit == 1 && state.history.capacity() == 0 {
            state.history.reserve_exact(1);
        }
        let evicted = append(&mut state.history, self.0.limit, (Arc::new(value), 0));
        if let Some((_, waiting)) = &evicted {
            // Cursors that missed the evicted value and those that just
            // finished reading it now need the same oldest value.
            add_readers(&mut state.first, *waiting);
        }
        state.revision = next;
        state.closed = closed;
        drop(state);
        self.0.changed.notify_guarded();
        drop(evicted);
        Ok(count)
    }

    // Watch only. Replace the current value even without receivers. With an
    // expected revision, leave a newer value alone and return None.
    fn replace(&self, value: T, expected: Option<u64>) -> Result<Option<Arc<T>>, SendError<T>> {
        let mut state = self.0.state.lock().unwrap();
        let (next, closed) = match update::prepare(state.revision, state.closed, expected) {
            update::Update::Closed => return Err(SendError(value)),
            update::Update::Conflict => {
                drop(state);
                drop(value);
                return Ok(None);
            }
            update::Update::Publish(next, closed) => (next, closed),
        };
        // Watch does not count readers per value.
        let old = append(&mut state.history, self.0.limit, (Arc::new(value), 0));
        state.revision = next;
        state.closed = closed;
        drop(state);
        self.0.changed.notify_guarded();
        Ok(old.map(|(value, _)| value))
    }

    fn snapshot(&self) -> (Arc<T>, u64, bool) {
        let state = self.0.state.lock().unwrap();
        let value = state.history.back().unwrap().0.clone();
        (value, state.revision, state.closed)
    }

    fn subscribe(&self) -> Cursor<T> {
        let shared = self.0.clone();
        let mut state = shared.state.lock().unwrap();
        state.receivers += 1;
        if !shared.watch {
            let end = state.history.len();
            add_readers(state.boundary(end), 1);
        }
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
        let mut state = shared.state.lock().unwrap();
        state.receivers += 1;
        if !shared.watch {
            let index = frontier(state.revision, state.history.len(), self.seen);
            add_readers(state.boundary(index), 1);
        }
        drop(state);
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
        if self.shared.watch {
            return;
        }
        if state.receivers == 0 {
            state.first = 0;
            let old = std::mem::take(&mut state.history);
            drop(state);
            crate::primitives::run_batch(old, drop);
            return;
        }
        let index = frontier(state.revision, state.history.len(), self.seen);
        leave(state.boundary(index));
        // The slowest cursor can be many items behind its successor.
        // Run all payload destructors after unlocking, including on reentry.
        let State { history, first, .. } = &mut *state;
        let retired = release_prefix(history, first);
        drop(state);
        crate::primitives::run_batch(retired, drop);
    }
}

impl<T> Cursor<T> {
    fn check(shared: &Shared<T>, seen: &mut u64) -> Option<Result<Arc<T>, broadcast::RecvError>> {
        let mut state = shared.state.lock().unwrap();
        if shared.watch {
            return observe(state.revision, state.closed, seen).map(|revision| match revision {
                Some(_) => Ok(state.history.back().unwrap().0.clone()),
                None => Err(broadcast::RecvError::Closed),
            });
        }
        match locate(state.revision, state.history.len(), state.closed, seen) {
            Position::Wait => None,
            Position::Closed => Some(Err(broadcast::RecvError::Closed)),
            Position::Lagged(n) => Some(Err(broadcast::RecvError::Lagged(n))),
            Position::Index(index) => {
                leave(state.boundary(index));
                add_readers(state.boundary(index + 1), 1);
                // A last read moves the channel's Arc directly to its caller.
                Some(Ok(state
                    .retire()
                    .unwrap_or_else(|| state.history[index].0.clone())))
            }
        }
    }

    async fn recv(&mut self) -> Result<Arc<T>, broadcast::RecvError> {
        loop {
            // A notification in a previous turn grants no quota in this
            // one. Check before moving the cursor or reporting lag.
            std::future::poll_fn(crate::coop::poll_available).await;
            if let Some(value) = Self::check(&self.shared, &mut self.seen) {
                crate::coop::spend();
                return value;
            }
            let wait = self.shared.changed.listen();
            if let Some(value) = Self::check(&self.shared, &mut self.seen) {
                crate::coop::spend();
                return value;
            }
            // A publisher can be preempted between unlocking and
            // notifying. An older publication may already be seen.
            super::wait_for_retry(wait).await;
        }
    }
}

macro_rules! endpoints {
    () => {
        /// A cloneable publishing endpoint. Dropping the last clone closes the
        /// channel. Receivers can still observe what they have not seen.
        pub struct Sender<T>(Arc<Publisher<T>>);
        /// A receiving endpoint with its own position.
        pub struct Receiver<T>(Cursor<T>);
        impl<T> Clone for Sender<T> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> Clone for Receiver<T> {
            /// Create a receiver at the same position. Both then advance on their own.
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> Sender<T> {
            /// Publish without waiting and return the receiver count at that moment. The
            /// count does not mean those receivers will read the value.
            ///
            /// Fails with the value, leaving the channel unchanged, when it is closed or
            /// currently has no receivers.
            pub fn send(&self, value: T) -> Result<usize, SendError<T>> {
                self.0.send(value)
            }
            /// Create a receiver that sees only values sent from now on. This also works
            /// after all other receivers are gone.
            pub fn subscribe(&self) -> Receiver<T> {
                Receiver(self.0.subscribe())
            }
            /// Reject further sends from every clone. Current receivers may drain unseen
            /// values. Returns true only for the call that closed the channel.
            pub fn close(&self) -> bool {
                self.0.close()
            }
            /// Number of receivers at the time of the call.
            pub fn receiver_count(&self) -> usize {
                let publisher = self.0.as_ref();
                publisher.0.state.lock().unwrap().receivers
            }
        }
    };
}

/// A bounded, ordered history with a separate cursor for each receiver.
///
/// Sending never waits for space. A full history drops the oldest value,
/// and a receiver that had not read it gets [`RecvError::Lagged`] with the
/// number of missed values before it resumes at the oldest retained one.
/// The channel drops each value once every receiver has read it or is gone. A
/// received `Arc` stays valid regardless.
///
/// [`RecvError::Lagged`]: broadcast::RecvError::Lagged
///
/// ```
/// use ritsu::{channel::broadcast, LocalExecutor};
///
/// let (tx, mut fast) = broadcast::channel(2);
/// let mut slow = fast.clone();
/// LocalExecutor::new().run_until(async {
///     tx.send(1).unwrap();
///     assert_eq!(*fast.recv().await.unwrap(), 1);
///     tx.send(2).unwrap();
///     tx.send(3).unwrap();
///     assert_eq!(*fast.recv().await.unwrap(), 2);
///
///     // The history only holds 2 and 3 by now.
///     assert_eq!(slow.recv().await, Err(broadcast::RecvError::Lagged(1)));
///     assert_eq!(*slow.recv().await.unwrap(), 2);
/// });
/// ```
pub mod broadcast {
    use super::*;
    endpoints!();

    /// Why a receive returned no value.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RecvError {
        /// This many values were dropped before this receiver read them. The next
        /// receive continues at the oldest retained value.
        Lagged(u64),
        /// The channel is closed and this receiver has seen everything retained.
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

    /// Why a nonblocking receive returned no value.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum TryRecvError {
        /// The receiver is caught up and the channel is open.
        Empty,
        /// This many values were dropped before this receiver read them. The next
        /// receive continues at the oldest retained value.
        Lagged(u64),
        /// The channel is closed and this receiver has seen everything retained.
        Closed,
    }
    impl std::fmt::Display for TryRecvError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Empty => f.write_str("no unseen broadcast messages"),
                Self::Lagged(n) => write!(f, "missed {n} broadcast messages"),
                Self::Closed => f.write_str("broadcast closed"),
            }
        }
    }
    impl std::error::Error for TryRecvError {}
    /// Create a channel that keeps at most `capacity` values for slow receivers.
    ///
    /// # Panics
    /// Panics if the capacity is zero.
    pub fn channel<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = pair(capacity, None);
        (Sender(tx), Receiver(rx))
    }
    impl<T> Receiver<T> {
        /// Take the next value without waiting.
        pub fn try_recv(&mut self) -> Result<Arc<T>, TryRecvError> {
            match Cursor::check(&self.0.shared, &mut self.0.seen) {
                None => Err(TryRecvError::Empty),
                Some(result) => result.map_err(|error| match error {
                    RecvError::Lagged(missed) => TryRecvError::Lagged(missed),
                    RecvError::Closed => TryRecvError::Closed,
                }),
            }
        }
        /// Wait for the next unseen value. Dropping a pending receive leaves the
        /// position unchanged. Unlike Tokio's broadcast receive, this shares
        /// the value as `Arc<T>` rather than cloning `T`. After `Lagged(n)`
        /// retry to read the oldest retained value; `Closed` is terminal.
        pub async fn recv(&mut self) -> Result<Arc<T>, RecvError> {
            self.0.recv().await
        }
    }
}

/// A single current value. Updates between two observations coalesce, so a
/// receiver sees the newest value but not necessarily every value.
///
/// ```
/// use ritsu::{channel::watch, LocalExecutor};
///
/// let (tx, mut rx) = watch::channel("starting");
/// LocalExecutor::new().run_until(async {
///     assert_eq!(*rx.latest(), "starting");
///     tx.send("running").unwrap();
///     tx.send("stopping").unwrap();
///     assert_eq!(*rx.changed().await.unwrap(), "stopping");
///     drop(tx);
///     assert!(rx.changed().await.is_err());
/// });
/// ```
///
/// As in Tokio, [`send`](watch::Sender::send) rejects the value and keeps the
/// current one when there are no receivers. Use
/// [`send_replace`](watch::Sender::send_replace) or
/// [`send_modify`](watch::Sender::send_modify) to update the value regardless, so
/// that later subscribers see it.
pub mod watch {
    use super::*;
    pub use crate::channel::RecvError;
    endpoints!();
    /// Create a channel with a current value. The first receiver counts the
    /// initial value as already seen.
    pub fn channel<T>(initial: T) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = pair(1, Some(initial));
        (Sender(tx), Receiver(rx))
    }
    impl<T> Sender<T> {
        /// Read the current value.
        pub fn latest(&self) -> Arc<T> {
            self.0.snapshot().0
        }
        /// Replace the current value and return the previous one, even without
        /// receivers. Fails with the value only when the channel is closed.
        pub fn send_replace(&self, value: T) -> Result<Arc<T>, SendError<T>> {
            self.0
                .replace(value, None)
                .map(|old| old.expect("a watch always holds a value"))
        }
        /// Change a copy of the current value and publish it, even without
        /// receivers. Returns false if the channel is closed.
        ///
        /// No lock is held while `modify` runs, so it may use this channel. If
        /// another update is published meanwhile, the result is discarded and
        /// `modify` runs again on the newer value. No update is lost.
        pub fn send_modify(&self, mut modify: impl FnMut(&mut T)) -> bool
        where
            T: Clone,
        {
            loop {
                let (current, revision, closed) = self.0.snapshot();
                if closed {
                    return false;
                }
                let mut value = T::clone(&current);
                drop(current);
                modify(&mut value);
                match self.0.replace(value, Some(revision)) {
                    Ok(Some(_)) => return true,
                    Ok(None) => {}
                    Err(_) => return false,
                }
            }
        }
    }
    impl<T> Receiver<T> {
        /// Read the current value without marking it as seen.
        pub fn latest(&self) -> Arc<T> {
            self.0
                .shared
                .state
                .lock()
                .unwrap()
                .history
                .back()
                .unwrap()
                .0
                .clone()
        }
        /// Wait for a value this receiver has not seen and return the newest one.
        /// Fails once the channel is closed and the last value was seen.
        /// Dropping a pending wait leaves the position unchanged.
        pub async fn changed(&mut self) -> Result<Arc<T>, RecvError> {
            match self.0.recv().await {
                Ok(value) => Ok(value),
                Err(broadcast::RecvError::Closed) => Err(RecvError),
                Err(broadcast::RecvError::Lagged(_)) => unreachable!("a watch cursor coalesces"),
            }
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::coop;
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Poll, Waker},
    };

    fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn exhausted<F: Future>(future: Pin<&mut F>) {
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            assert!(poll(future).is_pending());
        });
    }

    #[test]
    fn yield_after_notification_preserves_the_broadcast_lag_report() {
        let (tx, mut rx) = broadcast::channel(1);
        {
            let mut wait = std::pin::pin!(rx.recv());
            assert!(poll(wait.as_mut()).is_pending());
            tx.send(1).unwrap();
            tx.send(2).unwrap();
            exhausted(wait.as_mut());
        }
        assert_eq!(rx.try_recv(), Err(broadcast::TryRecvError::Lagged(1)));
        assert_eq!(*rx.try_recv().unwrap(), 2);
    }

    #[test]
    fn yield_after_notification_preserves_the_watch_revision() {
        let (tx, mut rx) = watch::channel(0);
        {
            let mut wait = std::pin::pin!(rx.changed());
            assert!(poll(wait.as_mut()).is_pending());
            tx.send(3).unwrap();
            exhausted(wait.as_mut());
        }
        let result = poll(std::pin::pin!(rx.changed()));
        assert_eq!(result, Poll::Ready(Ok(Arc::new(3))));
    }
}
