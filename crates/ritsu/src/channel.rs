//! Channels between tasks and threads.
//!
//! | Module | Use it for |
//! | --- | --- |
//! | [`bounded`], [`unbounded`] | FIFO queues with any number of senders and receivers |
//! | [`mpsc`], [`spsc`] | The same with a single receiver, or also a single sender |
//! | [`rendezvous`] | Handoff without a buffer |
//! | [`priority`] | A bounded queue ordered by a priority byte |
//! | [`broadcast`] | A bounded history; slow receivers can miss values |
//! | [`watch`] | The latest value of some state |
//! | [`actor`] | Requests with typed replies |
//! | [`pipe`] | A bounded byte stream |
//! | [`oneshot`] | A single value |
//!
//! Channels do not need a Ritsu executor. Sending values across threads requires
//! `Send`. `broadcast` and `watch` share values through `Arc`, so the values
//! must also be `Sync` for those channels to cross threads.
//!
//! Closing a queue rejects new values and keeps accepted ones readable.
//! Cancelling a pending receive on any channel consumes nothing. Cancelling a
//! pending send drops the value it holds. The [`pipe`] module describes its own
//! rules.
pub mod actor;
mod fair;
mod fanout;
mod many;
pub mod oneshot;
pub mod pipe;
pub mod priority;
pub mod rendezvous;
mod retry_charge;
mod wait_input;
mod wake_pair;
mod withdrawal;
use crate::primitives::{retire_committed, wake_batch, wake_committed};
use crate::sys::{
    hint,
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
};
use fair::FairQueue;
pub use fanout::{broadcast, watch};
use std::{
    collections::VecDeque,
    fmt,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

include!("channel_hint.rs");
#[path = "channel_steps.rs"]
mod channel_steps;
use channel_steps::{admit_input, commit, consume, permit_read, seal};
pub use channel_steps::{TryRecvError, TrySendError};
#[path = "retire_fifo.rs"]
mod retire_fifo;
use retire_fifo::close_fifo;
include!("close_channel.rs");
#[path = "sleeper_steps.rs"]
mod sleeper_steps;
use sleeper_steps::{enroll, resume, signal};
#[path = "batch_steps.rs"]
mod batch_steps;
use batch_steps::detach_batch;
#[path = "writer_steps.rs"]
mod writer_steps;
use writer_steps::{pass_writer, start_writer};
#[path = "retry_steps.rs"]
mod retry_steps;
use retry_steps::{retry_ready, transfer_retry};
include!("retry_cut.rs");
include!("channel/drop_retry.rs");
mod retry_role;
use retry_role::{new_role, route, RetryRole};
mod suspension;
use suspension::{consume_pending, suspend, Suspended};

/// The channel is closed and every accepted value has been received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecvError;

/// The channel is closed. Carries the value that was not sent, which Debug does
/// not print.
#[derive(PartialEq, Eq)]
pub struct SendError<T>(pub T);

impl<T> fmt::Debug for SendError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendError").finish_non_exhaustive()
    }
}

impl<T> TrySendError<T> {
    /// Recover the value that was not sent.
    pub fn into_inner(self) -> T {
        match self {
            Self::Closed(v) | Self::Full(v) => v,
        }
    }
    /// Whether the send failed because the channel is closed. Retrying cannot
    /// succeed.
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed(_))
    }
    /// Whether the send failed only for lack of capacity.
    pub fn is_full(&self) -> bool {
        matches!(self, Self::Full(_))
    }
}
impl TryRecvError {
    /// Whether the channel is closed and drained.
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }
    /// Whether the channel was empty but still open.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}
impl<T> SendError<T> {
    /// Recover the value that was not sent.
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
    readers: FairQueue,
    writers: FairQueue,
}
impl<T> State<T> {
    // Free capacity for a sender, queued values for a receiver.
    fn available(&self, sending: bool, limit: usize) -> usize {
        if sending {
            limit - self.queue.len()
        } else {
            self.queue.len()
        }
    }
}
struct Shared<T> {
    state: Mutex<State<T>>,
    limit: usize,
    available: Condvar,
    hint: Hint,
}
impl<T> Shared<T> {
    fn wait_readable(&self) -> MutexGuard<'_, State<T>> {
        let mut state = self.state.lock().unwrap();
        loop {
            let State {
                queue,
                closed,
                sleepers,
                readers,
                ..
            } = &mut *state;
            if !enroll(sleepers, readers.unreserved(queue.len()), *closed) {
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
        if let Some(values) = discarded {
            crate::primitives::run_batch(values, drop);
        }
        changed
    }
}
// Only cloneable sides need another Arc to count their members. A
// single endpoint owns the corresponding group directly. Both forms
// run the same group destructor exactly once.
mod group_drop;
use group_drop::{final_endpoint, policy, CloseKind};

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
        self.shared.close(final_endpoint(SEND));
    }
}

/// A cloneable sending endpoint of [`bounded`], [`unbounded`] or [`mpsc`].
///
/// Dropping the last clone closes the channel. Values already accepted stay
/// available to receivers.
pub struct Sender<T>(Arc<Producers<T>>);
/// A cloneable receiving endpoint of [`bounded`] or [`unbounded`].
///
/// Clones compete for values, so each value reaches one receiver. Dropping
/// the last clone closes the channel and drops the values still queued.
pub struct Receiver<T>(Arc<Consumers<T>>);
macro_rules! common {
    ($endpoint:ident) => {
        impl<T> Clone for $endpoint<T> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        observers!($endpoint);
    };
}
// Shared by every endpoint, cloneable or not.
macro_rules! observers {
    ($endpoint:ident) => {
        impl<T> $endpoint<T> {
            fn shared(&self) -> &Shared<T> {
                &self.0.shared
            }
            /// Stop admission and preserve all accepted values for draining.
            ///
            /// This closes the channel for every endpoint and wakes all pending
            /// operations. Pending sends that have not committed fail with their value.
            /// Returns true only for the call that closed the channel.
            pub fn close(&self) -> bool {
                self.shared().close(CloseKind::Explicit)
            }
            /// Whether sends are rejected. Accepted values may still be queued.
            pub fn is_closed(&self) -> bool {
                self.shared().state.lock().unwrap().closed
            }
            /// Number of queued values. A snapshot that other endpoints can change
            /// immediately. Values held by pending sends are not counted.
            pub fn len(&self) -> usize {
                self.shared().state.lock().unwrap().queue.len()
            }
            /// Whether no value was queued at the time of the call.
            pub fn is_empty(&self) -> bool {
                self.len() == 0
            }
            /// Whether the queue was at capacity at the time of the call.
            pub fn is_full(&self) -> bool {
                self.len() == self.shared().limit
            }
            /// The capacity, or None for an unbounded channel.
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
            readers: FairQueue::default(),
            writers: FairQueue::default(),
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
/// Create a multi-producer, multi-consumer channel holding at most
/// `capacity` values. Use [`rendezvous`] for a channel without a buffer.
///
/// Values are received in the order they were committed. Waiting operations
/// are woken in FIFO order. A newer caller can take the capacity or value that
/// an operation was woken for, but only once. The operation keeps its place
/// and the next unit is set aside for it, so it cannot starve.
///
/// Because of that reservation, a nonblocking call can report `Full` or `Empty`
/// although [`Sender::len`] shows room or a value.
/// [`Receiver::recv_batch_blocking`] takes the whole queue regardless.
///
/// ```
/// use ritsu::{channel, LocalExecutor};
///
/// let (tx, rx) = channel::bounded(1);
/// LocalExecutor::new().run_until(async {
///     tx.send("first").await.unwrap();
///     // The buffer is full, so a second send would wait.
///     assert!(tx.try_send("second").unwrap_err().is_full());
///
///     drop(tx);
///     assert_eq!(rx.recv().await, Ok("first"));
///     assert!(rx.recv().await.is_err());
/// });
/// ```
///
/// # Panics
/// Panics if the capacity is zero or `usize::MAX`.
pub fn bounded<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    multiple(bounded_sides(capacity))
}
/// Create a multi-producer, multi-consumer channel without a capacity limit.
///
/// Sends never wait for capacity, so a slow receiver lets the queue grow
/// without bound. Ordering and closure match [`bounded`].
pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
    multiple(sides(usize::MAX))
}

// Each successful transfer wakes at most one asynchronous peer. A ticket
// removed by the peer carries a retry opportunity, never ownership of data.
// Cancelling it must forward the wake while the condition still holds.
struct Subscription<'a, T, P, const SEND: bool, const ONE: bool = false> {
    shared: &'a Shared<T>,
    pending: Suspended<P, SEND>,
}
// The payload is never structurally pinned. No pinned reference to it
// escapes and the commit consumes it by value, even for a !Unpin message.
impl<T, P, const SEND: bool, const ONE: bool> Unpin for Subscription<'_, T, P, SEND, ONE> {}

impl<T, P, const SEND: bool, const ONE: bool> Subscription<'_, T, P, SEND, ONE> {
    fn queue(state: &mut State<T>) -> &mut FairQueue {
        route::<_, SEND>(&mut state.readers, &mut state.writers)
    }
    fn ready(&self, state: &State<T>) -> bool {
        retry_ready(SEND, state.closed, state.queue.len(), self.shared.limit)
    }
    // A caller without a place in the queue also leaves reserved units.
    fn ready_first(&self, state: &mut State<T>) -> bool {
        let available = state.available(SEND, self.shared.limit);
        state.closed || Self::queue(state).unreserved(available) > 0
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
            let mut state = self.shared.state.lock().unwrap();
            if self.ready_first(&mut state) {
                if crate::coop::exhausted() {
                    drop(state);
                    return crate::coop::defer(cx);
                }
                crate::coop::spend();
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
        let available = state.available(SEND, self.shared.limit);
        let closed = state.closed;
        if ONE {
            Self::queue(&mut state).recover_exclusive(&mut self.pending.role.ticket);
        }
        // Waiting observers still need a refresh on an exhausted poll.
        // Defer only an actual grant, keeping any selected ticket live.
        if crate::coop::exhausted()
            && Self::queue(&mut state).grantable(self.pending.role.ticket, available, closed)
        {
            drop(state);
            retire_committed(Some(wake));
            return crate::coop::defer(cx);
        }
        let turn =
            Self::queue(&mut state).poll(&mut self.pending.role.ticket, wake, available, closed);
        if turn.granted {
            crate::coop::spend();
        }
        let (result, old) = retry_cut!(
            (turn.granted, turn.retired),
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
                crate::primitives::retire_observer(old);
                #[cfg(feature = "runtime-debug")]
                crate::runtime_debug::waiting(crate::runtime_debug::Wait::Channel);
                Poll::Pending
            }
        }
    }
}

impl<T, const ONE: bool> Future for Subscription<'_, T, T, true, ONE> {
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

impl<T, const ONE: bool> Future for Subscription<'_, T, (), false, ONE> {
    type Output = Result<T, RecvError>;
    #[inline(always)]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let result = std::task::ready!(self
            .get_mut()
            .retry(cx, |shared, state, (), _| shared.pop(state)));
        match result {
            Ok((value, writer)) => {
                if let Some(wake) = writer {
                    #[cfg(feature = "runtime-debug")]
                    let _source =
                        crate::runtime_debug::from(crate::runtime_debug::Event::Channel, 0);
                    wake_committed(wake);
                }
                Poll::Ready(Ok(value))
            }
            Err(TryRecvError::Closed) => Poll::Ready(Err(RecvError)),
            Err(TryRecvError::Empty) => unreachable!("reader rechecked under the same lock"),
        }
    }
}

// A notification is a hint. A peer may take the unit before the next
// check. If the listener was already ready, the loop did not suspend
// and must pay for its retry. Sleeping and refreshing remain free.
pub(crate) async fn wait_for_retry(mut listener: impl Future<Output = ()> + Unpin) {
    let mut immediate = true;
    std::future::poll_fn(|cx| {
        let result = Pin::new(&mut listener).poll(cx);
        #[cfg(feature = "runtime-debug")]
        if result.is_pending() {
            crate::runtime_debug::waiting(crate::runtime_debug::Wait::Channel);
        }
        if retry_charge::observe(&mut immediate, result.is_ready()) {
            crate::coop::spend();
        }
        result
    })
    .await;
}

// The future may be cancelled before its first poll or while a budget
// check is pending. The queued offer or listener replaces this owner.
pub(crate) use wait_input::SendInput;

impl<T> Drop for SendInput<T> {
    #[inline]
    fn drop(&mut self) {
        // There is no observer or relay here. Ordinary field drop propagates
        // a first panic directly. During unwind isolate a secondary panic.
        if std::mem::needs_drop::<T>() && self.0.is_some() && std::thread::panicking() {
            abandon_input(None, None, &mut self.0);
        }
    }
}

// Priority and mailbox waits own both a listener and an unsent value.
// Taking the value on success disarms the cancellation batch.
pub(crate) async fn wait_with_input<T, F>(value: T, listener: F) -> T
where
    F: Future<Output = ()> + Unpin,
{
    struct Waiting<F, T>(Option<F>, Option<T>);
    impl<F, T> Drop for Waiting<F, T> {
        fn drop(&mut self) {
            if self.1.is_some() {
                crate::primitives::run_batch([true, false], |observer| {
                    drop(wait_input::visit(&mut self.0, &mut self.1, observer));
                });
            }
        }
    }

    let mut waiting = Waiting(Some(listener), Some(value));
    wait_for_retry(waiting.0.as_mut().unwrap()).await;
    waiting.1.take().unwrap()
}

// An unpublished input and the last reference to a waker can both run
// user destructors. Finish each independently, preserving the first failure.
fn abandon_input<T>(old: Option<Waker>, forward: Option<Waker>, input: &mut Option<T>) {
    use withdrawal::Action;
    let (retire, wake, last) = withdrawal::plan(old, forward);
    let actions = retire.into_iter().chain(wake).chain(std::iter::once(last));
    crate::primitives::run_batch(actions, |action| match action {
        Action::Retire(waker) => drop(waker),
        Action::Wake(waker) => waker.wake(),
        Action::Discard => drop(input.take()),
    });
}

impl<T, P, const SEND: bool, const ONE: bool> Drop for Subscription<'_, T, P, SEND, ONE> {
    #[inline]
    fn drop(&mut self) {
        if self.pending.role.ticket.is_none() {
            // An unpolled or budget-deferred send can still own its input.
            if SEND && std::mem::needs_drop::<P>() && self.pending.payload.is_some() {
                abandon_input(None, None, &mut self.pending.payload);
            }
            return;
        }
        let mut state = self.shared.state.lock().unwrap();
        let (old, forward) = cancel_retry!(
            Self::queue(&mut state).abandon(&mut self.pending.role.ticket),
            self.ready(&state),
            Self::queue(&mut state).select()
        );
        // Dropping an overdue receiver releases the value set aside for it.
        let sleeping =
            !SEND && signal(state.sleepers) && state.readers.unreserved(state.queue.len()) > 0;
        drop(state);
        if sleeping {
            self.shared.available.notify_one();
        }
        if SEND && std::mem::needs_drop::<P>() {
            abandon_input(old, forward, &mut self.pending.payload);
            return;
        }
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
        #[cfg(feature = "runtime-debug")]
        let _source = crate::runtime_debug::from(crate::runtime_debug::Event::Channel, 0);
        wake_pair::deliver(self.writer, self.reader, wake_committed);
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
        self.hint.publish(self.limit, state.queue.len());
        let reader = state.readers.select();
        let writer = if pass_writer(waited, state.queue.len(), self.limit) {
            state.writers.select()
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
        self.hint.publish(self.limit, state.queue.len());
        let writer = if start_writer(before, self.limit) {
            state.writers.select()
        } else {
            None
        };
        Ok((value, writer))
    }
}

impl<T> Producers<T> {
    fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.try_send_with(value, |value| value)
    }

    // Build the message only once it is admitted, so a rejection returns the
    // input itself. The conversion runs under the lock. It must be internal
    // and may allocate, but not call or drop user code.
    fn try_send_with<P>(
        &self,
        input: P,
        build: impl FnOnce(P) -> T,
    ) -> Result<(), TrySendError<P>> {
        let shared = &self.shared;
        let mut state = shared.state.lock().unwrap();
        let available = state.available(true, shared.limit);
        let free = state.writers.unreserved(available);
        let input = admit_input(state.closed, free, input)?;
        let Ok(wake) = shared.push(&mut state, build(input), false) else {
            unreachable!("capacity was checked under the same lock")
        };
        drop(state);
        wake.deliver(&shared.available);
        Ok(())
    }

    /// Cancelling a pending send discards its uncommitted value.
    fn send<const ONE: bool>(&self, value: T) -> Subscription<'_, T, T, true, ONE> {
        Subscription {
            shared: &self.shared,
            pending: suspend(value),
        }
    }
}
impl<T> Consumers<T> {
    fn try_recv(&self) -> Result<T, TryRecvError> {
        let shared = &self.shared;
        let mut state = shared.state.lock().unwrap();
        let free = state.readers.unreserved(state.queue.len());
        if !permit_read(state.closed, free) {
            return Err(TryRecvError::Empty);
        }
        let (value, writer) = shared.pop(&mut state)?;
        drop(state);
        if let Some(wake) = writer {
            wake_committed(wake);
        }
        Ok(value)
    }
    /// Cancelling a receive before Ready consumes nothing.
    fn recv<const ONE: bool>(&self) -> Subscription<'_, T, (), false, ONE> {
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
        shared.hint.publish(shared.limit, state.queue.len());
        let writer = if start_writer(before, shared.limit) {
            state.writers.select()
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

    pub(crate) fn try_send_with<P>(
        &self,
        input: P,
        build: impl FnOnce(P) -> T,
    ) -> Result<(), TrySendError<P>> {
        self.0.try_send_with(input, build)
    }

    // The waiting future owns the input. See Producers::try_send_with.
    pub(crate) async fn send_with<P>(
        &self,
        input: P,
        build: impl FnOnce(P) -> T,
    ) -> Result<(), SendError<P>> {
        let shared = self.shared();
        let mut waiting = Subscription::<_, _, true> {
            shared,
            pending: suspend(input),
        };
        let mut build = Some(build);
        let result = std::future::poll_fn(|cx| {
            waiting.retry(cx, |shared, state, input, waited| {
                if state.closed {
                    return Err(SendError(input));
                }
                let build = build.take().expect("sent once");
                match shared.push(state, build(input), waited) {
                    Ok(wake) => Ok(wake),
                    Err(_) => unreachable!("writer rechecked under the same lock"),
                }
            })
        })
        .await;
        result.map(|wake| wake.deliver(&shared.available))
    }

    /// Send without waiting. The error returns the value when the channel is full
    /// or closed. This can overtake a pending [`Sender::send`] once.
    /// After that the next room is set aside for it, and this reports `Full`.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.0.try_send(value)
    }
    /// Wait for capacity and send. Fails with the value if the channel closes
    /// first. Success means the value was queued, not that it was received.
    ///
    /// Dropping the future before it completes discards the unsent value. To
    /// keep the value, use [`Sender::try_send`].
    ///
    /// Freed capacity wakes one waiting sender, and that one wakes the next when it is
    /// done. If it is only kept, neither polled nor dropped, all others that wait go on
    /// waiting, however many places are free. New sends still find them. Drop a pending
    /// send, instead of keeping it across unrelated work.
    ///
    /// # Panics
    /// The future panics if polled again after completing.
    pub fn send(
        &self,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.0.send::<false>(value)
    }
}

impl<T> Receiver<T> {
    /// Take the oldest value without waiting.
    ///
    /// This can overtake a pending [`Receiver::recv`] once. After that the next value
    /// is set aside for it, and this reports `Empty`.
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        self.0.try_recv()
    }
    /// Wait for the oldest value. Fails once the channel is closed and drained.
    ///
    /// Dropping the future before it completes consumes nothing. A wake it
    /// received but did not use passes to another waiting receiver.
    ///
    /// Each value wakes one waiting receiver. If that future is neither polled
    /// nor dropped, the value waits in the queue while other receivers sleep.
    /// Drop a pending receive, instead of keeping it across unrelated work.
    ///
    /// # Panics
    /// The future panics if polled again after completing.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn recv(&self) -> impl std::future::Future<Output = Result<T, RecvError>> + '_ {
        let recv = self.0.recv::<false>();
        #[cfg(feature = "runtime-debug")]
        let recv = crate::runtime_debug::at(recv);
        recv
    }
    /// Block the thread until a value arrives or the channel is closed and
    /// drained. For dedicated blocking threads. Never call this from a future,
    /// because it stalls the executor.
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

/// The only sender of an [`spsc`] channel. It cannot be cloned.
///
/// Sending borrows it mutably, so at most one send is in progress. Dropping
/// it closes the channel and leaves accepted values readable.
///
/// ```compile_fail
/// let (mut tx, _rx) = ritsu::channel::spsc::bounded(1);
/// let pending = tx.send(1);
/// tx.try_send(2).unwrap();
/// drop(pending);
/// ```
pub struct SingleSender<T>(Producers<T>);

/// The only receiver of an [`mpsc`] or [`spsc`] channel. It cannot be cloned.
///
/// Dropping it closes the channel and drops the values still queued.
///
/// ```compile_fail
/// let (_tx, rx) = ritsu::channel::mpsc::bounded::<u8>(1);
/// let duplicate = rx.clone();
/// ```
pub struct SingleReceiver<T>(Consumers<T>);
observers!(SingleSender);
observers!(SingleReceiver);
impl<T> SingleSender<T> {
    /// Send without waiting. The error returns the value when the channel is full
    /// or closed.
    pub fn try_send(&mut self, value: T) -> Result<(), TrySendError<T>> {
        self.0.try_send(value)
    }
    /// Wait for capacity and send. Fails with the value if the channel closes
    /// first. Dropping the future before it completes discards the unsent value.
    ///
    /// # Panics
    /// The future panics if polled again after completing.
    pub fn send(
        &mut self,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.0.send::<true>(value)
    }
}
impl<T> SingleReceiver<T> {
    /// Take the oldest value without waiting.
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.0.try_recv()
    }
    /// Wait for the oldest value. Fails once the channel is closed and drained.
    /// Dropping the future before it completes consumes nothing.
    ///
    /// # Panics
    /// The future panics if polled again after completing.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn recv(&mut self) -> impl std::future::Future<Output = Result<T, RecvError>> + '_ {
        let recv = self.0.recv::<true>();
        #[cfg(feature = "runtime-debug")]
        let recv = crate::runtime_debug::at(recv);
        recv
    }
    /// Block the thread until a value arrives or the channel is closed and
    /// drained. Never call this from a future, because it stalls the executor.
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
}
/// Single-producer, single-consumer channels. Neither endpoint can be cloned.
pub mod spsc {
    pub use super::{SingleReceiver as Receiver, SingleSender as Sender};
    /// Create a channel holding at most `n` values.
    ///
    /// # Panics
    /// Panics if `n` is zero or `usize::MAX`.
    pub fn bounded<T>(n: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::bounded_sides(n);
        (Sender(tx), Receiver(rx))
    }
    /// Create a channel without a capacity limit. Sends never wait for capacity.
    pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::sides(usize::MAX);
        (Sender(tx), Receiver(rx))
    }
}
/// Multi-producer, single-consumer channels.
///
/// `recv().await` returns `Err(RecvError)` when all senders are gone and
/// the queue is empty, where Tokio's MPSC receiver returns `None`.
///
/// ```
/// use ritsu::{channel::mpsc, LocalExecutor};
///
/// let (tx, mut rx) = mpsc::bounded(4);
/// let worker = std::thread::spawn({
///     let tx = tx.clone();
///     move || tx.try_send(1).unwrap()
/// });
/// tx.try_send(2).unwrap();
/// drop(tx);
///
/// let sum = LocalExecutor::new().run_until(async move {
///     let mut sum = 0;
///     // The loop ends after both senders are gone and the queue is empty.
///     while let Ok(value) = rx.recv().await {
///         sum += value;
///     }
///     sum
/// });
/// worker.join().unwrap();
/// assert_eq!(sum, 3);
/// ```
pub mod mpsc {
    pub use super::{Sender, SingleReceiver as Receiver};
    /// Create a channel holding at most `n` values.
    ///
    /// # Panics
    /// Panics if `n` is zero or `usize::MAX`.
    pub fn bounded<T>(n: usize) -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::bounded_sides(n);
        (Sender(super::Arc::new(tx)), Receiver(rx))
    }
    /// Create a channel without a capacity limit. Sends never wait for capacity.
    pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
        let (tx, rx) = super::sides(usize::MAX);
        (Sender(super::Arc::new(tx)), Receiver(rx))
    }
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

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::coop;
    use std::{
        // Wakers need this Arc in every build, see sys.rs.
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::Wake,
    };

    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn exhausted(run: impl FnOnce()) {
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            run();
        });
    }

    #[test]
    fn an_immediate_receive_does_not_clone_its_waker() {
        let (tx, rx) = bounded(1);
        tx.try_send(1).unwrap();
        let observer = Arc::new(Count::default());
        let waker = Waker::from(observer.clone());
        let mut receive = rx.0.recv::<false>();
        let result = receive.retry(&mut Context::from_waker(&waker), |shared, state, (), _| {
            let references = Arc::strong_count(&observer);
            shared.pop(state).map(|(value, _)| (value, references))
        });
        assert_eq!(result, Poll::Ready(Ok((1, 2))));
    }

    #[test]
    fn cancelling_a_selected_receive_on_empty_does_not_wake_the_next() {
        let (tx, rx) = bounded(1);
        let mut first = Box::pin(rx.recv());
        let mut next = std::pin::pin!(rx.recv());
        let observer = Arc::new(Count::default());
        let waker = Waker::from(observer.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(first
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert!(next.as_mut().poll(&mut cx).is_pending());
        tx.try_send(1).unwrap();
        assert_eq!(rx.try_recv(), Ok(1));
        drop(first);
        assert_eq!(observer.0.load(Ordering::Relaxed), 0);
        tx.try_send(2).unwrap();
        assert_eq!(observer.0.load(Ordering::Relaxed), 1);
        assert_eq!(next.as_mut().poll(&mut cx), Poll::Ready(Ok(2)));
    }

    #[test]
    fn batch_deferral_keeps_then_passes_the_turn() {
        let (tx, rx) = bounded(2);
        let mut out = vec![0];
        let mut batch = Box::pin(rx.recv_many(&mut out, 2));
        let mut cx = Context::from_waker(Waker::noop());
        let next = Arc::new(Count::default());
        let waker = Waker::from(next.clone());
        let mut other = std::pin::pin!(rx.recv());
        assert!(batch.as_mut().poll(&mut cx).is_pending());
        assert!(other
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        tx.try_send(1).unwrap();
        exhausted(|| assert!(batch.as_mut().poll(&mut cx).is_pending()));
        assert_eq!(next.0.load(Ordering::Relaxed), 0);
        drop(batch);
        assert_eq!(out, [0]);
        assert_eq!(next.0.load(Ordering::Relaxed), 1);
        assert_eq!(other.as_mut().poll(&mut cx), Poll::Ready(Ok(1)));
        tx.try_send(2).unwrap();
        tx.try_send(3).unwrap();
        coop::scoped(|| {
            for _ in 2..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            assert_eq!(
                std::pin::pin!(rx.recv_many(&mut out, 2)).poll(&mut cx),
                Poll::Ready(2)
            );
            assert!(!coop::exhausted());
            coop::spend();
            assert!(coop::exhausted());
        });
        assert_eq!(out, [0, 2, 3]);
    }

    #[test]
    fn immediate_retry_notifications_cannot_spin_past_the_poll_budget() {
        let event = crate::primitives::DeferredEvent::default();
        let signal = Arc::new(Count::default());
        let waker = Waker::from(signal.clone());
        let mut cx = Context::from_waker(&waker);
        let attempts = std::cell::Cell::new(0);
        let mut retry = std::pin::pin!(async {
            let mut value = String::from("retained");
            for _ in 0..=coop::DEFAULT_BUDGET {
                std::future::poll_fn(coop::poll_available).await;
                let wait = event.listen();
                // Another caller takes the unit after notification but
                // before this waiter retries. The input remains private.
                event.notify_guarded();
                attempts.set(attempts.get() + 1);
                value = wait_with_input(value, wait).await;
            }
            value
        });
        assert!(coop::scoped(|| retry.as_mut().poll(&mut cx)).is_pending());
        assert_eq!(attempts.get(), coop::DEFAULT_BUDGET);
        assert_eq!(signal.0.load(Ordering::Relaxed), 1);
        let ready = coop::scoped(|| retry.as_mut().poll(&mut cx));
        assert_eq!(ready, Poll::Ready(String::from("retained")));
    }

    #[test]
    fn suspended_retry_preserves_the_resuming_turns_last_unit() {
        let event = crate::primitives::DeferredEvent::default();
        let mut wait = std::pin::pin!(wait_for_retry(event.listen()));
        let mut cx = Context::from_waker(Waker::noop());
        exhausted(|| assert!(wait.as_mut().poll(&mut cx).is_pending()));
        let signal = Arc::new(Count::default());
        let waker = Waker::from(signal.clone());
        let mut cx = Context::from_waker(&waker);
        for _ in 0..3 {
            coop::scoped(|| {
                for _ in 1..coop::DEFAULT_BUDGET {
                    coop::spend();
                }
                assert!(wait.as_mut().poll(&mut cx).is_pending());
                assert!(!coop::exhausted());
            });
        }
        event.notify_guarded();
        assert_eq!(signal.0.load(Ordering::Relaxed), 1);
        coop::scoped(|| {
            for _ in 1..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            assert!(wait.as_mut().poll(&mut cx).is_ready());
            assert!(!coop::exhausted());
            coop::spend();
            assert!(coop::exhausted());
        });
    }

    #[test]
    fn builders_run_only_after_an_open_grant() {
        let (tx, rx) = bounded(1);
        let calls = std::cell::Cell::new(0);
        let convert = |n| {
            calls.set(calls.get() + 1);
            n + 10
        };
        tx.try_send(1).unwrap();
        assert_eq!(tx.try_send_with(2, convert), Err(TrySendError::Full(2)));
        let mut cx = Context::from_waker(Waker::noop());
        let mut waiting = std::pin::pin!(tx.send_with(3, convert));
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
        assert_eq!(rx.try_recv(), Ok(1));
        // The first selection loses to a direct sender. Its retry
        // reserves the next free slot, including across quota deferral.
        tx.try_send(4).unwrap();
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
        assert_eq!(rx.try_recv(), Ok(4));
        exhausted(|| assert!(waiting.as_mut().poll(&mut cx).is_pending()));
        assert_eq!(tx.try_send_with(5, convert), Err(TrySendError::Full(5)));
        assert_eq!(calls.get(), 0);
        assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        assert_eq!(rx.try_recv(), Ok(13));
        tx.try_send_with(6, convert).unwrap();
        let mut closing = std::pin::pin!(tx.send_with(7, convert));
        assert!(closing.as_mut().poll(&mut cx).is_pending());
        tx.close();
        assert_eq!(
            closing.as_mut().poll(&mut cx),
            Poll::Ready(Err(SendError(7)))
        );
        assert_eq!(tx.try_send_with(8, convert), Err(TrySendError::Closed(8)));
        assert_eq!(calls.get(), 2);
        assert_eq!(rx.try_recv(), Ok(16));
    }

    #[test]
    fn first_queued_grant_can_pass_a_writer_turn_before_registration() {
        let (tx, rx) = bounded(2);
        tx.try_send(1).unwrap();
        tx.try_send(2).unwrap();
        let mut older = std::pin::pin!(tx.send(3));
        let mut next = std::pin::pin!(tx.send(4));
        let mut cx = Context::from_waker(Waker::noop());
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut other = Context::from_waker(&waker);
        assert!(older.as_mut().poll(&mut cx).is_pending());
        assert!(next.as_mut().poll(&mut other).is_pending());
        let mut fresh = tx.0.send::<false>(5);
        // Reproduce the second lock acquisition after two concurrent
        // receives. Only the first receiver selected a waiting writer.
        assert_eq!(rx.try_recv(), Ok(1));
        assert_eq!(rx.try_recv(), Ok(2));
        assert_eq!(count.0.load(Ordering::Relaxed), 0);
        let Poll::Ready(Ok(wake)) = fresh.queued(&mut cx, Shared::push) else {
            panic!("unreserved slot must admit the queued sender");
        };
        wake.deliver(&tx.shared().available);
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert_eq!(next.as_mut().poll(&mut other), Poll::Ready(Ok(())));
        assert_eq!(rx.try_recv(), Ok(5));
        assert_eq!(rx.try_recv(), Ok(4));
    }

    #[test]
    fn selected_receiver_and_sender_yield_before_committing() {
        let (tx, rx) = bounded(1);
        let mut receiving = std::pin::pin!(rx.recv());
        let mut first = Context::from_waker(Waker::noop());
        assert!(receiving.as_mut().poll(&mut first).is_pending());
        tx.try_send(1).unwrap();
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        exhausted(|| assert!(receiving.as_mut().poll(&mut cx).is_pending()));
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        let mut sending = std::pin::pin!(tx.send(2));
        assert!(sending.as_mut().poll(&mut first).is_pending());
        assert_eq!(receiving.as_mut().poll(&mut first), Poll::Ready(Ok(1)));
        exhausted(|| assert!(sending.as_mut().poll(&mut cx).is_pending()));
        assert_eq!(count.0.load(Ordering::Relaxed), 2);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(sending.as_mut().poll(&mut first), Poll::Ready(Ok(())));
        assert_eq!(rx.try_recv(), Ok(2));
    }

    #[test]
    fn deferred_close_drains_reserved_payload_and_returns_private_input() {
        let (tx, rx) = bounded(1);
        let mut idle = Context::from_waker(Waker::noop());
        let mut owner = std::pin::pin!(rx.recv());
        assert!(owner.as_mut().poll(&mut idle).is_pending());
        tx.try_send(Arc::new(0)).unwrap();
        assert_eq!(rx.try_recv(), Ok(Arc::new(0)));
        assert!(owner.as_mut().poll(&mut idle).is_pending());

        let accepted = Arc::new(1);
        let private = Arc::new(2);
        tx.try_send(accepted.clone()).unwrap();
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        let count = Arc::new(Count::default());
        let observer = Waker::from(count.clone());
        let mut cx = Context::from_waker(&observer);
        let mut writer = std::pin::pin!(tx.send(private.clone()));
        assert!(writer.as_mut().poll(&mut cx).is_pending());
        assert!(tx.close());
        assert_eq!(count.0.load(Ordering::Relaxed), 1);

        exhausted(|| {
            assert!(owner.as_mut().poll(&mut idle).is_pending());
            assert!(writer.as_mut().poll(&mut idle).is_pending());
        });
        assert_eq!(rx.len(), 1);
        let mut fresh = std::pin::pin!(rx.recv());
        exhausted(|| assert!(fresh.as_mut().poll(&mut idle).is_pending()));
        let Poll::Ready(Ok(value)) = fresh.as_mut().poll(&mut idle) else {
            panic!("closed queue did not drain");
        };
        assert!(Arc::ptr_eq(&value, &accepted));
        assert_eq!(owner.as_mut().poll(&mut idle), Poll::Ready(Err(RecvError)));
        let Poll::Ready(Err(SendError(input))) = writer.as_mut().poll(&mut idle) else {
            panic!("close did not return the original input");
        };
        assert!(Arc::ptr_eq(&input, &private));
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn blocked_attempts_leave_room_for_a_ready_sibling() {
        let (_tx, rx) = bounded::<u8>(1);
        let (tx, ready) = bounded(1);
        tx.try_send(7).unwrap();
        coop::scoped(|| {
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..=coop::DEFAULT_BUDGET {
                assert!(std::pin::pin!(rx.recv()).poll(&mut cx).is_pending());
            }
            assert_eq!(
                std::pin::pin!(ready.recv()).poll(&mut cx),
                Poll::Ready(Ok(7))
            );
        });
    }

    #[test]
    fn exhausted_repoll_refreshes_a_blocked_observer_without_spinning() {
        let (tx, rx) = bounded(1);
        let mut receiving = std::pin::pin!(rx.recv());
        let old = Arc::new(Count::default());
        let new = Arc::new(Count::default());
        for count in [&old, &new] {
            let waker = Waker::from(count.clone());
            let mut cx = Context::from_waker(&waker);
            exhausted(|| assert!(receiving.as_mut().poll(&mut cx).is_pending()));
        }
        assert_eq!(new.0.load(Ordering::Relaxed), 0);
        tx.try_send(5).unwrap();
        assert_eq!(old.0.load(Ordering::Relaxed), 0);
        assert_eq!(new.0.load(Ordering::Relaxed), 1);
    }
}
