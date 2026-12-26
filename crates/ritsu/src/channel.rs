//! FIFO handoff with explicit closure and cancellation-safe waits.
//! Single-side endpoints require exclusive access and cannot be cloned.
pub mod actor;
mod fanout;
pub mod pipe;
pub mod priority;
pub mod rendezvous;
use crate::primitives::{retire_committed, wake_batch, wake_committed, RegisteredTickets};
pub use fanout::{broadcast, watch};
use std::{
    collections::VecDeque,
    fmt,
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc, Condvar, Mutex,
    },
};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

include!("channel_hint.rs");
include!("channel_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
channel_steps!(rust_items);
include!("retire_fifo.rs");
include!("close_channel.rs");
include!("sleeper_steps.rs");
include!("batch_steps.rs");
batch_steps!(rust_items);
sleeper_steps!(rust_items);
retire_fifo!(rust_items);
include!("writer_steps.rs");
writer_steps!(rust_items);
include!("retry_steps.rs");
include!("retry_cut.rs");
include!("channel/drop_retry.rs");
retry_steps!(rust_items);
include!("channel/retry_role.rs");
retry_role!(rust_items);
include!("channel/suspension.rs");
suspension!(rust_items);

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
    readers: RegisteredTickets,
    writers: RegisteredTickets,
}
struct Shared<T> {
    state: Mutex<State<T>>,
    limit: usize,
    available: Condvar,
    hint: Hint,
}
impl<T> Shared<T> {
    fn wait_readable(&self) -> std::sync::MutexGuard<'_, State<T>> {
        let mut state = self.state.lock().unwrap();
        loop {
            let State {
                queue,
                closed,
                sleepers,
                ..
            } = &mut *state;
            if !enroll(sleepers, queue.len(), *closed) {
                return state;
            }
            state = self.available.wait(state).unwrap();
            resume(&mut state.sleepers);
        }
    }

    fn close(&self, kind: CloseKind) -> bool {
        let (discard, guarded) = policy(kind);
        let mut state = self.state.lock().unwrap();
        let State { queue, closed, .. } = &mut *state;
        let (batch, discarded) = close_channel!(
            close_fifo(queue, closed, discard),
            state.readers.batch(),
            state.writers.batch()
        );
        drop(state);
        let changed = batch.is_some();
        if let Some((readers, writers)) = batch {
            self.available.notify_all();
            close_observers(readers.into_values().chain(writers.into_values()), guarded);
        }
        drop(discarded);
        changed
    }
}
// Only cloneable sides need another Arc to count their members. A
// single endpoint owns the corresponding group directly. Both forms
// run the same group destructor exactly once.
include!("channel/group_drop.rs");
close_policy!(rust_items);

fn close_observers(observers: impl Iterator<Item = Waker>, guarded: bool) {
    // A destructor must finish notifications before dropping the remaining
    // payloads. Otherwise a callback panic can overlap a payload panic.
    if guarded {
        observers.for_each(wake_committed);
    } else {
        wake_batch(observers);
    }
}
struct EndpointGroup<T, const SEND: bool> {
    shared: Arc<Shared<T>>,
}
type Producers<T> = EndpointGroup<T, true>;
type Consumers<T> = EndpointGroup<T, false>;
impl<T, const SEND: bool> Drop for EndpointGroup<T, SEND> {
    fn drop(&mut self) {
        final_endpoint!(self.shared, SEND);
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
                &self.0.shared
            }
            /// Stop admission and preserve all accepted values for draining.
            pub fn close(&self) -> bool {
                self.shared().close(CloseKind::Explicit)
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

fn sides<T>(limit: usize) -> (Producers<T>, Consumers<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: VecDeque::new(),
            closed: false,
            sleepers: 0,
            readers: RegisteredTickets::default(),
            writers: RegisteredTickets::default(),
        }),
        limit,
        available: Condvar::new(),
        hint: Hint::default(),
    });
    (
        Producers {
            shared: shared.clone(),
        },
        Consumers { shared },
    )
}

fn bounded_sides<T>(capacity: usize) -> (Producers<T>, Consumers<T>) {
    assert!(
        capacity > 0 && capacity < usize::MAX,
        "invalid bounded capacity"
    );
    sides(capacity)
}

fn multiple<T>((tx, rx): (Producers<T>, Consumers<T>)) -> (Sender<T>, Receiver<T>) {
    (Sender(Arc::new(tx)), Receiver(Arc::new(rx)))
}
/// Multi-producer, multi-consumer. Zero capacity is reserved for rendezvous.
pub fn bounded<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    multiple(bounded_sides(capacity))
}
pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
    multiple(sides(usize::MAX))
}

// Each successful transfer wakes at most one asynchronous peer. A ticket
// removed by the peer carries a retry opportunity, never ownership of data.
// Cancelling it must forward the wake while the condition still holds.
struct Subscription<'a, T, P, const SEND: bool> {
    shared: &'a Shared<T>,
    pending: Suspended<P, SEND>,
}
// The payload is never structurally pinned. No pinned reference to it
// escapes and the commit consumes it by value, even for a !Unpin message.
impl<T, P, const SEND: bool> Unpin for Subscription<'_, T, P, SEND> {}

impl<T, P, const SEND: bool> Subscription<'_, T, P, SEND> {
    fn queue(state: &mut State<T>) -> &mut RegisteredTickets {
        route::<_, SEND>(&mut state.readers, &mut state.writers)
    }
    fn ready(&self, state: &State<T>) -> bool {
        retry_ready(SEND, state.closed, state.queue.len(), self.shared.limit)
    }
    // The operation is an internal queue mutation. Consuming a selected
    // retry and committing the payload share one critical section.
    #[inline(always)]
    fn retry<R>(
        &mut self,
        cx: &mut Context<'_>,
        operation: impl FnOnce(&Shared<T>, &mut State<T>, P, bool) -> R,
    ) -> Poll<R> {
        if self.pending.role.ticket.is_none() {
            assert!(
                self.pending.payload.is_some(),
                "channel future polled after completion"
            );
            std::task::ready!(crate::coop::poll_checkpoint(cx));
            let mut state = self.shared.state.lock().unwrap();
            if self.ready(&state) {
                return Poll::Ready(operation(
                    self.shared,
                    &mut state,
                    consume_pending(&mut self.pending),
                    false,
                ));
            }
            drop(state);
        }
        self.queued(cx, operation)
    }

    #[inline(never)]
    fn queued<R>(
        &mut self,
        cx: &mut Context<'_>,
        operation: impl FnOnce(&Shared<T>, &mut State<T>, P, bool) -> R,
    ) -> Poll<R> {
        let wake = cx.waker().clone();
        if self.pending.role.ticket.is_none() && self.shared.limit == 1 {
            self.shared.hint.probe(SEND);
        }
        // A stale hint cannot skip registration or claim readiness.
        let mut state = self.shared.state.lock().unwrap();
        let ready = self.ready(&state);
        let (result, old) = retry_cut!(
            Self::queue(&mut state).poll_retry(&mut self.pending.role.ticket, wake, ready),
            operation(
                self.shared,
                &mut state,
                consume_pending(&mut self.pending),
                true
            )
        );
        drop(state);
        match result {
            Some(result) => {
                retire_committed(old);
                Poll::Ready(result)
            }
            None => {
                drop(old);
                Poll::Pending
            }
        }
    }
}

impl<T> Future for Subscription<'_, T, T, true> {
    type Output = Result<(), SendError<T>>;
    #[inline(always)]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let result = std::task::ready!(this.retry(cx, Shared::push));
        match result {
            Ok(wake) => {
                wake.deliver(&this.shared.available);
                Poll::Ready(Ok(()))
            }
            Err(TrySendError::Closed(value)) => Poll::Ready(Err(SendError(value))),
            Err(TrySendError::Full(_)) => unreachable!("writer rechecked under the same lock"),
        }
    }
}

impl<T> Future for Subscription<'_, T, (), false> {
    type Output = Result<T, RecvError>;
    #[inline(always)]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let result = std::task::ready!(self
            .get_mut()
            .retry(cx, |shared, state, (), _| shared.pop(state)));
        match result {
            Ok((value, writer)) => {
                if let Some(wake) = writer {
                    wake_committed(wake);
                }
                Poll::Ready(Ok(value))
            }
            Err(TryRecvError::Closed) => Poll::Ready(Err(RecvError)),
            Err(TryRecvError::Empty) => unreachable!("reader rechecked under the same lock"),
        }
    }
}

fn select(queue: &mut RegisteredTickets) -> Option<Waker> {
    queue.select().map(|(_, wake)| wake)
}
impl<T, P, const SEND: bool> Drop for Subscription<'_, T, P, SEND> {
    #[inline]
    fn drop(&mut self) {
        if self.pending.role.ticket.is_none() {
            return;
        }
        let mut state = self.shared.state.lock().unwrap();
        let (old, forward) = cancel_retry!(
            Self::queue(&mut state).abandon(&mut self.pending.role.ticket),
            self.ready(&state),
            select(Self::queue(&mut state))
        );
        drop(state);
        crate::primitives::retire_observer(old);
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
        if let Some(wake) = self.writer {
            wake_committed(wake);
        }
        if let Some(wake) = self.reader {
            wake_committed(wake);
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
            sleeping: signal(state.sleepers),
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

impl<T> Producers<T> {
    fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let shared = &self.shared;
        let wake = shared.push(&mut shared.state.lock().unwrap(), value, false)?;
        wake.deliver(&shared.available);
        Ok(())
    }

    /// Cancelling a pending send discards its uncommitted value.
    fn send(&self, value: T) -> Subscription<'_, T, T, true> {
        Subscription {
            shared: &self.shared,
            pending: suspend(value),
        }
    }
}
impl<T> Consumers<T> {
    fn try_recv(&self) -> Result<T, TryRecvError> {
        let shared = &self.shared;
        let (value, writer) = shared.pop(&mut shared.state.lock().unwrap())?;
        if let Some(wake) = writer {
            wake_committed(wake);
        }
        Ok(value)
    }
    /// Cancelling a receive before Ready consumes nothing.
    fn recv(&self) -> Subscription<'_, T, (), false> {
        Subscription {
            shared: &self.shared,
            pending: suspend(()),
        }
    }
    /// For dedicated blocking workers. Never call from a cooperative poll.
    fn recv_blocking(&self) -> Result<T, RecvError> {
        let shared = &self.shared;
        let mut state = shared.wait_readable();
        let (value, writer) = shared.pop(&mut state).map_err(|_| RecvError)?;
        drop(state);
        if let Some(wake) = writer {
            wake_committed(wake);
        }
        Ok(value)
    }
    fn recv_batch_blocking(&self, out: &mut VecDeque<T>) -> Result<(), RecvError> {
        assert!(out.is_empty());
        let shared = &self.shared;
        let mut state = shared.wait_readable();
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
            wake_committed(wake);
        }
        Ok(())
    }
}

impl<T> Sender<T> {
    // Like the final producer, a draining service seals without discarding.
    // Isolate pending senders individually so a hostile waker cannot abort drain.
    pub(crate) fn close_guarded(&self) {
        self.shared().close(CloseKind::ProducersGone);
    }

    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.0.try_send(value)
    }
    /// Cancelling a pending send discards its uncommitted value.
    pub fn send(
        &self,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.0.send(value)
    }
}

impl<T> Receiver<T> {
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        self.0.try_recv()
    }
    /// Cancelling a receive before Ready consumes nothing.
    pub fn recv(&self) -> impl std::future::Future<Output = Result<T, RecvError>> + '_ {
        self.0.recv()
    }
    /// For dedicated blocking workers. Never call from a cooperative poll.
    pub fn recv_blocking(&self) -> Result<T, RecvError> {
        self.0.recv_blocking()
    }
    /// Wait for at least one item and swap the entire FIFO into `out`.
    /// Returns `RecvError` when closed and drained. The returned batch can
    /// exceed the previous capacity of `out`. Drain it before the next call.
    /// Use on a dedicated blocking thread, outside cooperative polls.
    ///
    /// # Panics
    /// Panics if `out` is not empty.
    pub fn recv_batch_blocking(&self, out: &mut VecDeque<T>) -> Result<(), RecvError> {
        self.0.recv_batch_blocking(out)
    }
}

/// The sole producer owns the close right directly.
/// ```compile_fail
/// let (mut tx, _rx) = ritsu::channel::spsc::bounded(1);
/// let pending = tx.send(1);
/// tx.try_send(2).unwrap();
/// drop(pending);
/// ```
pub struct SingleSender<T>(Producers<T>);

/// A single consumer cannot clone the final discard right.
/// ```compile_fail
/// let (_tx, rx) = ritsu::channel::mpsc::bounded::<u8>(1);
/// let duplicate = rx.clone();
/// ```
pub struct SingleReceiver<T>(Consumers<T>);
impl<T> SingleSender<T> {
    pub fn try_send(&mut self, value: T) -> Result<(), TrySendError<T>> {
        self.0.try_send(value)
    }
    pub fn send(
        &mut self,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.0.send(value)
    }
    pub fn close(&self) -> bool {
        self.0.shared.close(CloseKind::Explicit)
    }
    pub fn is_closed(&self) -> bool {
        self.0.shared.state.lock().unwrap().closed
    }
}
impl<T> SingleReceiver<T> {
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.0.try_recv()
    }
    pub fn recv(&mut self) -> impl std::future::Future<Output = Result<T, RecvError>> + '_ {
        self.0.recv()
    }
    pub fn recv_blocking(&mut self) -> Result<T, RecvError> {
        self.0.recv_blocking()
    }
    /// Wait for at least one item and swap the entire FIFO into `out`.
    /// Returns `RecvError` when closed and drained. The returned batch can
    /// exceed the previous capacity of `out`. Drain it before the next call.
    /// Use on a dedicated blocking thread, outside cooperative polls.
    ///
    /// # Panics
    /// Panics if `out` is not empty.
    pub fn recv_batch_blocking(&mut self, out: &mut VecDeque<T>) -> Result<(), RecvError> {
        self.0.recv_batch_blocking(out)
    }
    pub fn close(&self) -> bool {
        self.0.shared.close(CloseKind::Explicit)
    }
    pub fn is_closed(&self) -> bool {
        self.0.shared.state.lock().unwrap().closed
    }
}
pub mod spsc {
    pub use super::{SingleReceiver as Receiver, SingleSender as Sender};
    pub fn bounded<T>(n: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::bounded_sides(n);
        (Sender(tx), Receiver(rx))
    }
    pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::sides(usize::MAX);
        (Sender(tx), Receiver(rx))
    }
}
pub mod mpsc {
    pub use super::{Sender, SingleReceiver as Receiver};
    pub fn bounded<T>(n: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::bounded_sides(n);
        (Sender(super::Arc::new(tx)), Receiver(rx))
    }
    pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::sides(usize::MAX);
        (Sender(super::Arc::new(tx)), Receiver(rx))
    }
}
pub mod mpmc {
    pub use super::{bounded, unbounded, Receiver, Sender};
}

#[cfg(test)]
mod batch {
    use super::*;
    #[test]
    fn batch_and_single_receivers_leave_together_on_close() {
        let (tx, rx) = bounded(64);
        let mut values = std::thread::scope(|scope| {
            let single = scope.spawn(|| {
                let mut values = Vec::new();
                while let Ok(value) = rx.recv_blocking() {
                    values.push(value);
                }
                values
            });
            let batched = scope.spawn(|| {
                let mut values = Vec::new();
                let mut batch = VecDeque::new();
                while rx.recv_batch_blocking(&mut batch).is_ok() {
                    assert!(!batch.is_empty());
                    values.extend(batch.drain(..));
                }
                values
            });
            while rx.shared().state.lock().unwrap().sleepers < 2 {
                std::thread::yield_now();
            }
            for value in 0..64 {
                tx.try_send(value).unwrap();
            }
            assert!(tx.close());
            let mut all = single.join().unwrap();
            all.extend(batched.join().unwrap());
            all
        });
        values.sort_unstable();
        assert_eq!(values, (0..64).collect::<Vec<_>>());
        assert_eq!(rx.shared().state.lock().unwrap().sleepers, 0);
    }
}
