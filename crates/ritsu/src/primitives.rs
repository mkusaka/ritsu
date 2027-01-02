//! Events, wait queues and the semaphore. The public ones are in [`crate::sync`].
//!
//! Wakers are called after the internal lock is released, so a waker may use the same
//! object.
use crate::sys::sync::Mutex;
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

#[cfg_attr(not(feature = "internals"), allow(dead_code))]
pub(crate) mod registration;
mod reset;
#[cfg_attr(not(feature = "internals"), allow(dead_code))]
pub(crate) mod signals;
pub(crate) mod version_steps;
mod versioned;
pub(crate) mod wait_steps;
pub(crate) use registration::AtomicWaker;
pub use reset::{ManualResetEvent, ManualWait};
pub use signals::{AutoResetEvent, Notified, Notify};
pub use versioned::{VersionListener, VersionedEvent};
pub(crate) use wait_steps::forward;
use wait_steps::*;

#[path = "permit_steps.rs"]
mod permit_steps;
use permit_steps::release_credit;
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
mod grant_steps;
use grant_steps::{abandon, rejoin, subscribe};
mod listener_steps;
use listener_steps::{listening, poll_listener};
mod finish_steps;
use finish_steps::finish_one;
mod failure_steps;
use failure_steps::retain_failure;

include!("primitives/visit_steps.rs");
visit_steps!(rust_items);
mod subscription_steps;
use subscription_steps::poll_retry;
mod reset_steps;
use reset_steps::{enter, merge_signal, raise, reset_flag, take_signal};
#[path = "sync/grant_request.rs"]
mod grant_request;
use grant_request::request_grant;
mod credit_steps;
use credit_steps::{cancel_credit, give, needs_budget, poll_credit};
mod lease_steps;
use lease_steps::{commit_lease, stage_lease};
mod mutex_steps;
use mutex_steps::{cancel_lock, claim_mutex, poll_lock, select_lock, take_unreserved};

pub(crate) fn try_lock_slot<T>(slot: &mut Option<T>, reserved: bool) -> Option<T> {
    take_unreserved(slot, reserved)
}

// An outstanding ticket absent from the map has already been granted.
// Monotonic tickets avoid ABA between a grant and its eventual observation.
pub(crate) type Ticket = u128;

// Pre-enrollment can leave a slot without a callback. Credit and
// mutex queues enroll on poll, so every selection owns a Waker.
pub(crate) type Tickets = TicketQueue<Option<Waker>>;
pub(crate) type RegisteredTickets = TicketQueue<Waker>;

pub(crate) struct TicketQueue<W> {
    next: Ticket,
    pending: BTreeMap<Ticket, W>,
}

impl<W> Default for TicketQueue<W> {
    fn default() -> Self {
        Self {
            next: 0,
            pending: BTreeMap::new(),
        }
    }
}

impl<W> TicketQueue<W> {
    pub(crate) fn watermark(&self) -> Ticket {
        self.next
    }
    pub(crate) fn len(&self) -> usize {
        self.pending.len()
    }
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

impl Tickets {
    pub(crate) fn insert(&mut self, waker: Option<Waker>) -> Ticket {
        book(&mut self.pending, &mut self.next, waker)
    }
}

impl<W> TicketQueue<W> {
    pub(crate) fn abandon(&mut self, ticket: &mut Option<Ticket>) -> (Option<W>, bool) {
        abandon(&mut self.pending, ticket)
    }

    pub(crate) fn poll_retry(
        &mut self,
        ticket: &mut Option<Ticket>,
        next: W,
        ready: bool,
    ) -> (bool, Option<W>) {
        poll_retry(&mut self.pending, &mut self.next, ticket, next, ready)
    }

    pub(crate) fn remove(&mut self, ticket: Ticket) -> Option<W> {
        withdraw(&mut self.pending, ticket)
    }

    #[inline]
    pub(crate) fn select(&mut self) -> Option<(Ticket, W)> {
        if self.is_empty() {
            return None;
        }
        extract(&mut self.pending)
    }

    pub(crate) fn contains(&self, ticket: Ticket) -> bool {
        self.pending.contains_key(&ticket)
    }

    pub(crate) fn recover(&self, ticket: &mut Option<Ticket>) {
        recover(&self.pending, ticket);
    }

    /// Return a selected ticket to its original position.
    pub(crate) fn restore(&mut self, ticket: Ticket, waker: W) {
        let absent = rejoin(&mut self.pending, ticket, waker);
        assert!(absent, "ticket was still waiting");
    }

    pub(crate) fn batch(&mut self) -> BTreeMap<Ticket, W> {
        detach(&mut self.pending)
    }
}

mod empty_event;
mod inline_event_steps;
use empty_event::empty_event;
use inline_event_steps::*;

#[derive(Default)]
struct EventQueue {
    next: Ticket,
    head: Option<(Ticket, Option<Waker>)>,
    tail: BTreeMap<Ticket, Option<Waker>>,
}

impl EventQueue {
    #[inline]
    fn subscribe(state: &Mutex<Self>) -> Ticket {
        let mut queue = state.lock().unwrap();
        let EventQueue { next, head, tail } = &mut *queue;
        subscribe_event(head, tail, next, None)
    }

    // Shared driver threads must still visit other listeners if a callback unwinds.
    fn notify_guarded(state: &Mutex<Self>) -> usize {
        let (head, tail) = {
            let mut queue = state.lock().unwrap();
            if empty_event(&queue.head, &queue.tail) {
                return 0;
            }
            queue.batch()
        };
        let count = usize::from(head.is_some()) + tail.len();
        if let Some((_, Some(waker))) = head {
            wake_committed(waker);
        }
        for waker in tail.into_values().flatten() {
            wake_committed(waker);
        }
        count
    }

    fn select(&mut self) -> Option<(Ticket, Option<Waker>)> {
        select_event(&mut self.head, &mut self.tail)
    }
    fn batch(&mut self) -> (Head<Option<Waker>>, Tail<Option<Waker>>) {
        detach_event(&mut self.head, &mut self.tail)
    }
}

// Linux descriptor interests already have a shared owner. Listeners
// borrow that owner rather than acquiring another strong reference.
#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    not(feature = "inline-readiness")
))]
#[derive(Default)]
pub(crate) struct BorrowedEvent(Mutex<EventQueue>);

#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    not(feature = "inline-readiness")
))]
impl BorrowedEvent {
    pub(crate) fn retire(&self) {
        let (head, tail) = self.0.lock().unwrap().batch();
        for (_, waker) in head.into_iter().chain(tail) {
            retire_committed(waker);
        }
    }

    #[inline]
    pub(crate) fn listen(&self) -> impl Future<Output = ()> + '_ {
        Enrollment {
            ticket: EventQueue::subscribe(&self.0),
            queue: &self.0,
        }
    }
    pub(crate) fn notify_guarded(&self) {
        EventQueue::notify_guarded(&self.0);
    }
}

// Only for conditions rechecked under the publisher's mutex after listen().
// A failed recheck releases that mutex after publishing the registry, so
// any later publisher must see it. Earlier changes are covered by recheck.
#[derive(Default)]
pub(crate) struct DeferredEvent(std::sync::OnceLock<Event>);

impl DeferredEvent {
    #[inline]
    pub(crate) fn listen(&self) -> impl Future<Output = ()> + '_ {
        let event = self.0.get_or_init(Event::new);
        Enrollment {
            queue: event.0.as_ref(),
            ticket: event.subscribe(),
        }
    }

    pub(crate) fn notify_guarded(&self) {
        if let Some(event) = self.0.get() {
            event.notify_guarded();
        }
    }
}

/// A broadcast that reaches all existing listeners and stores nothing for
/// later ones.
///
/// Check the condition after calling [`Event::listen`] and before awaiting, so
/// a notification between the two is not missed. Clones share the same event.
///
/// ```
/// use ritsu::{sync::Event, LocalExecutor};
/// use std::sync::atomic::{AtomicBool, Ordering};
///
/// let ready = AtomicBool::new(false);
/// let event = Event::new();
///
/// let listener = event.listen();
/// ready.store(true, Ordering::Release);
/// assert_eq!(event.notify_all(), 1);
///
/// LocalExecutor::new().run_until(async {
///     if !ready.load(Ordering::Acquire) {
///         listener.await;
///     }
/// });
/// ```
#[derive(Clone, Default)]
pub struct Event(Arc<Mutex<EventQueue>>);

impl Event {
    /// Create an event without listeners.
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribe immediately, even before the first poll. The listener completes
    /// on the next notification.
    pub fn listen(&self) -> Listener {
        Listener(Enrollment {
            ticket: self.subscribe(),
            queue: self.0.clone(),
        })
    }

    #[inline]
    fn subscribe(&self) -> Ticket {
        EventQueue::subscribe(&self.0)
    }

    pub(crate) fn notify_guarded(&self) -> usize {
        EventQueue::notify_guarded(&self.0)
    }

    /// Mark every current listener ready and return their count.
    /// If a wake panics, finish the batch and resume the first panic.
    pub fn notify_all(&self) -> usize {
        let (head, tail) = self.0.lock().unwrap().batch();
        let count = usize::from(head.is_some()) + tail.len();
        if tail.is_empty() {
            if let Some((_, Some(waker))) = head {
                wake_selected(waker);
            }
        } else {
            wake_batch(
                head.into_iter()
                    .map(|(_, w)| w)
                    .chain(tail.into_values())
                    .flatten(),
            );
        }
        count
    }
}

// Once the peer owns a committed value, a callback must not unwind past
// its return path. Keep every callback outside the resource lock.
#[inline]
pub(crate) fn wake_committed(waker: Waker) {
    let _ = crate::blocking::isolated(|| waker.wake());
}

#[inline]
pub(crate) fn retire_committed(observer: Option<Waker>) {
    if let Some(waker) = observer {
        let _ = crate::blocking::isolated(|| drop(waker));
    }
}

// A guard can return a resource during unwinding. A second callback
// panic must not replace the original panic or abort the process.
fn finish_observer(waker: Waker, finish: impl FnOnce(Waker)) {
    finish_one(
        (waker, finish),
        std::thread::panicking(),
        |(waker, finish)| {
            let _ = crate::blocking::isolated(|| finish(waker));
        },
        |(waker, finish)| finish(waker),
    );
}

pub(crate) fn wake_selected(waker: Waker) {
    finish_observer(waker, Waker::wake);
}

// A cancelled registration can own the final strong reference to a
// user Wake object. Its destructor is a callback too. Caller unlocks first.
pub(crate) fn retire_observer(waker: Option<Waker>) {
    if let Some(waker) = waker {
        finish_observer(waker, drop);
    }
}

// Drain a detached batch even if multiple callbacks unwind. A secondary
// panic payload can itself execute arbitrary code when destroyed.
pub(crate) fn wake_batch(observers: impl IntoIterator<Item = Waker>) {
    run_batch(observers, Waker::wake);
}

// The iterator must not invoke user code. Each item gets an independent
// unwind guard, including when an executor drains unfinished futures.
pub(crate) fn run_batch<T>(items: impl IntoIterator<Item = T>, mut run: impl FnMut(T)) {
    let failure = visit_all(
        items,
        |item| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(item)))
                .err()
                .map(|payload| (payload, std::thread::panicking()))
        },
        |discard| {
            let _ = crate::blocking::isolated(|| drop(discard));
        },
    );
    if let Some(payload) = failure {
        std::panic::resume_unwind(payload);
    }
}

/// A future for the next notification of an [`Event`].
///
/// Dropping a pending listener unregisters it. Dropping one that was already
/// selected does not pass the notification to another listener.
#[must_use]
pub struct Listener(Enrollment<Arc<Mutex<EventQueue>>>);

impl Future for Listener {
    type Output = ();

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        Pin::new(&mut self.get_mut().0).poll(cx)
    }
}

// Public listeners own their queue. Internal listeners borrow it for the
// duration of a single wait, avoiding a reference count round trip.
struct Enrollment<Q: std::ops::Deref<Target = Mutex<EventQueue>>> {
    queue: Q,
    ticket: Ticket,
}

impl<Q: std::ops::Deref<Target = Mutex<EventQueue>> + Unpin> Future for Enrollment<Q> {
    type Output = ();

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if !listening(this.ticket) {
            return Poll::Ready(());
        }
        let next = cx.waker().clone();
        let mut queue = this.queue.lock().unwrap();
        let EventQueue { head, tail, .. } = &mut *queue;
        let replacement = refresh_event(head, tail, &mut this.ticket, Some(next));
        drop(queue);
        // Retiring the previous registration may run user code while
        // this listener is being polled from another destructor.
        match replacement {
            Ok(old) => {
                retire_observer(old);
                Poll::Pending
            }
            Err(unused) => {
                retire_observer(unused);
                Poll::Ready(())
            }
        }
    }
}

impl<Q: std::ops::Deref<Target = Mutex<EventQueue>>> Drop for Enrollment<Q> {
    fn drop(&mut self) {
        if listening(self.ticket) {
            let old = {
                let mut queue = self.queue.lock().unwrap();
                let EventQueue { head, tail, .. } = &mut *queue;
                cancel_event(head, tail, self.ticket)
            };
            retire_observer(old.flatten());
        }
    }
}

struct Pool {
    coalesce: bool,
    free: usize,
    queue: RegisteredTickets,
}

#[cfg(feature = "runtime-debug")]
use crate::runtime_debug::locks::{Attempt, Hold, Kind, Resource};

#[cfg(not(feature = "runtime-debug"))]
type PoolCell = Mutex<Pool>;
#[cfg(feature = "runtime-debug")]
struct PoolCell {
    inner: Mutex<Pool>,
    debug: Option<Resource>,
}
#[cfg(feature = "runtime-debug")]
impl std::ops::Deref for PoolCell {
    type Target = Mutex<Pool>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

type Shared = Arc<PoolCell>;

#[inline]
fn release(pool: &Shared) {
    let mut state = pool.lock().unwrap();
    let Pool {
        coalesce,
        free,
        queue,
    } = &mut *state;
    let wake = give(&mut queue.pending, free, *coalesce);
    drop(state);
    request_grant(wake);
}

// A grant already removed from the pool must survive an unwind from
// the unused observer's destructor. Disarm only after that drop returns.
struct Delivery(Option<Shared>);

impl Drop for Delivery {
    fn drop(&mut self) {
        if let Some(pool) = &self.0 {
            release(pool);
        }
    }
}

/// A fixed number of permits shared by all clones.
///
/// A returned permit goes directly to the oldest waiting acquisition, so new
/// callers cannot overtake the queue. Order starts at registration, not at
/// the call to [`Semaphore::acquire`]. A poll deferred by the cooperative
/// budget while a permit is free does not register. The number of permits
/// cannot change and the semaphore cannot be closed.
///
/// ```
/// use ritsu::{sync::Semaphore, LocalExecutor};
///
/// let slots = Semaphore::new(2);
/// LocalExecutor::new().run_until(async {
///     let first = slots.acquire().await;
///     let _second = slots.acquire().await;
///     assert!(slots.try_acquire().is_none());
///
///     drop(first);
///     assert_eq!(slots.available_permits(), 1);
/// });
/// ```
#[derive(Clone)]
pub struct Semaphore(Shared);

impl Semaphore {
    /// Create a semaphore with this many permits. With zero permits no
    /// acquisition ever completes.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn new(permits: usize) -> Self {
        let pool = Mutex::new(Pool {
            coalesce: false,
            free: permits,
            queue: RegisteredTickets::default(),
        });
        #[cfg(feature = "runtime-debug")]
        let pool = PoolCell {
            inner: pool,
            debug: Some(Resource::new(Kind::Semaphore)),
        };
        Self(Arc::new(pool))
    }

    /// Number of free permits. Excludes permits already handed to waiters that
    /// have yet to poll again.
    pub fn available_permits(&self) -> usize {
        self.0.lock().unwrap().free
    }

    /// Take a permit if one is free. This never overtakes queued waiters, because
    /// a permit is only free when nobody is queued.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_acquire(&self) -> Option<OwnedPermit> {
        let mut state = self.0.lock().unwrap();
        #[cfg(not(feature = "runtime-debug"))]
        return take_signal(&mut state.free).then(|| OwnedPermit(self.0.clone()));
        #[cfg(feature = "runtime-debug")]
        {
            if !take_signal(&mut state.free) {
                return None;
            }
            drop(state);
            let hold = match &self.0.debug {
                Some(resource) => resource.acquired(),
                None => Hold::default(),
            };
            Some(OwnedPermit(self.0.clone(), hold))
        }
    }

    /// Wait for a permit. The future joins the queue when a poll registers
    /// it because no permit is free.
    ///
    /// A permit that is given back goes to the oldest waiter. If that future is then only
    /// kept, neither polled nor dropped, nobody else gets the permit. Drop a pending
    /// acquire, instead of keeping it across other work.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn acquire(&self) -> Acquire {
        Acquire {
            pool: Some(self.0.clone()),
            ticket: None,
            #[cfg(feature = "runtime-debug")]
            attempt: Some(Attempt::new(std::panic::Location::caller())),
        }
    }
}

/// A permit that owns its semaphore and can move to another task or thread.
///
/// Dropping it returns the permit to the oldest queued acquisition. Forgetting
/// it removes the permit permanently.
#[must_use]
pub struct OwnedPermit(Shared, #[cfg(feature = "runtime-debug")] Hold);

impl Drop for OwnedPermit {
    fn drop(&mut self) {
        #[cfg(feature = "runtime-debug")]
        self.1.release();
        release(&self.0);
    }
}

/// The future returned by [`Semaphore::acquire`].
///
/// Dropping it leaves the queue. If a permit was already assigned to it, the
/// permit passes to the next waiter, so none is lost.
///
/// # Panics
/// Panics if polled again after completing.
#[must_use]
pub struct Acquire {
    pool: Option<Shared>,
    ticket: Option<Ticket>,
    #[cfg(feature = "runtime-debug")]
    attempt: Option<Attempt>,
}

impl Future for Acquire {
    type Output = OwnedPermit;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<OwnedPermit> {
        #[cfg(not(feature = "runtime-debug"))]
        return self.poll_grant(cx).map(OwnedPermit);
        #[cfg(feature = "runtime-debug")]
        {
            let this = self.get_mut();
            let result = Pin::new(&mut *this).poll_grant(cx);
            if this.ticket.is_some() {
                let resource = this.pool.as_ref().and_then(|pool| pool.debug.as_ref());
                if let Some((attempt, resource)) = this.attempt.as_mut().zip(resource) {
                    attempt.pending(resource);
                }
            }
            result.map(|pool| {
                let hold = this
                    .attempt
                    .as_mut()
                    .zip(pool.debug.as_ref())
                    .map_or_else(Hold::default, |(attempt, resource)| {
                        attempt.acquired(resource)
                    });
                OwnedPermit(pool, hold)
            })
        }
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
            if needs_budget(this.ticket, state.free) && crate::coop::exhausted() {
                drop(state);
                return crate::coop::defer(cx);
            }
            if take_signal(&mut state.free) {
                drop(state);
                crate::coop::spend();
                return Poll::Ready(commit_lease(&mut this.pool));
            }
        }
        let next = cx.waker().clone();
        let mut state = this
            .pool
            .as_ref()
            .expect("completed acquisition")
            .lock()
            .unwrap();
        let Pool { free, queue, .. } = &mut *state;
        // Cloning the waker may have consumed the remaining budget. A
        // selected ticket already owns its credit and must not be delayed.
        if crate::coop::exhausted() && needs_budget(this.ticket, *free) {
            drop(state);
            retire_committed(Some(next));
            return crate::coop::defer(cx);
        }
        let (ready, old) = poll_credit(
            &mut queue.pending,
            &mut queue.next,
            &mut this.ticket,
            free,
            next,
        );
        drop(state);
        let mut delivery = Delivery(stage_lease(&mut this.pool, ready));
        if ready {
            crate::coop::spend();
        }
        retire_observer(old);
        if ready {
            Poll::Ready(commit_lease(&mut delivery.0))
        } else {
            Poll::Pending
        }
    }
}

impl Drop for Acquire {
    fn drop(&mut self) {
        if let (Some(pool), Some(_)) = (&self.pool, self.ticket) {
            let mut state = pool.lock().unwrap();
            let Pool {
                coalesce,
                free,
                queue,
            } = &mut *state;
            let (old, wake) = cancel_credit(&mut queue.pending, &mut self.ticket, free, *coalesce);
            drop(state);
            request_grant(wake);
            retire_observer(old);
        }
    }
}

// Reuse the same FIFO credit protocol when the protected resource
// and permit state must be updated under the same mutex.
impl RegisteredTickets {
    pub(crate) fn select_lock(&mut self, reserved: &mut bool) -> Option<Waker> {
        select_lock(&mut self.pending, reserved).map(|(_, w)| w)
    }

    #[inline]
    pub(crate) fn claim_lock<T>(
        &self,
        slot: &mut Option<T>,
        reserved: &mut bool,
        ticket: &mut Option<Ticket>,
    ) -> (Option<T>, Option<&Waker>) {
        claim_mutex(slot, reserved, &self.pending, ticket)
    }

    #[inline]
    pub(crate) fn poll_lock<T>(
        &mut self,
        slot: &mut Option<T>,
        reserved: &mut bool,
        ticket: &mut Option<Ticket>,
        wake: Waker,
    ) -> (Option<T>, Option<Waker>) {
        poll_lock(
            slot,
            reserved,
            &mut self.pending,
            &mut self.next,
            ticket,
            wake,
        )
    }

    pub(crate) fn cancel_lock(
        &mut self,
        reserved: &mut bool,
        ticket: &mut Option<Ticket>,
    ) -> (Option<Waker>, Option<Waker>) {
        let (removed, next) = cancel_lock(&mut self.pending, reserved, ticket);
        (removed, next.map(|(_, w)| w))
    }

    pub(crate) fn take_credit(free: &mut usize) -> bool {
        take_signal(free)
    }
    pub(crate) fn claim_credit(
        &mut self,
        ticket: &mut Option<Ticket>,
        free: &mut usize,
        waker: Waker,
    ) -> (bool, Option<Waker>) {
        poll_credit(&mut self.pending, &mut self.next, ticket, free, waker)
    }
    pub(crate) fn return_credit(&mut self, free: &mut usize) -> Option<Waker> {
        give(&mut self.pending, free, false).map(|(_, w)| w)
    }
    pub(crate) fn abandon_credit(
        &mut self,
        ticket: &mut Option<Ticket>,
        free: &mut usize,
    ) -> (Option<Waker>, Option<Waker>) {
        let (old, wake) = cancel_credit(&mut self.pending, ticket, free, false);
        (old, wake.map(|(_, w)| w))
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn ticket_queue_is_empty_before_booking_and_after_selection() {
        let mut queue = Tickets::default();
        assert!(queue.is_empty());
        let ticket = queue.insert(None);
        assert!(!queue.is_empty());
        assert_eq!(queue.select().unwrap().0, ticket);
        assert!(queue.is_empty());
    }

    #[test]
    fn guarded_event_counts_all_subscriptions_even_before_poll() {
        let event = Event::new();
        let (first, second, third) = (event.listen(), event.listen(), event.listen());
        assert_eq!(event.notify_guarded(), 3);
        assert_eq!(event.notify_guarded(), 0);
        drop((first, second, third));
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    #[test]
    fn mutex_claim_reuses_the_observer_then_redeems_the_grant() {
        let mut queue = RegisteredTickets::default();
        let (mut slot, mut reserved, mut ticket) = (None, false, None);
        queue.poll_lock(&mut slot, &mut reserved, &mut ticket, Waker::noop().clone());
        let prior = queue.claim_lock(&mut slot, &mut reserved, &mut ticket).1;
        assert!(prior.is_some());
        slot = Some(42);
        queue.select_lock(&mut reserved).unwrap();
        let value = queue.claim_lock(&mut slot, &mut reserved, &mut ticket).0;
        assert_eq!(value, Some(42));
        assert!(!reserved && ticket.is_none());
    }

    #[test]
    fn budget_recheck_tracks_only_credits_taken_from_the_free_pool() {
        // A release can race the waker clone between the two locks of poll_grant.
        // Compare the decision at the second lock with the actual credit transfer.
        for queued in [false, true] {
            for releases in 0..=2 {
                let mut pending = std::collections::BTreeMap::new();
                let (mut next, mut ticket, mut free) = (0, None, 0);
                if queued {
                    let _ = poll_credit(&mut pending, &mut next, &mut ticket, &mut free, ());
                }
                for _ in 0..releases {
                    let _ = give(&mut pending, &mut free, false);
                }
                let before = free;
                let charge = needs_budget(ticket, free);
                let _ = poll_credit(&mut pending, &mut next, &mut ticket, &mut free, ());
                assert_eq!(
                    charge,
                    free < before,
                    "queued={queued}, releases={releases}"
                );
            }
        }
    }

    #[test]
    fn delivery_drop_returns_a_credit_before_exposing_an_owned_permit() {
        let semaphore = Semaphore::new(1);
        let permit = semaphore.try_acquire().unwrap();
        let mut waiter = semaphore.acquire();
        let mut peer = semaphore.acquire();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Pin::new(&mut waiter).poll(&mut cx).is_pending());
        assert!(Pin::new(&mut peer).poll(&mut cx).is_pending());
        drop(permit);
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Inject unwind exactly between the grant and the disarm.
            let mut state = semaphore.0.lock().unwrap();
            let Pool { free, queue, .. } = &mut *state;
            let (ready, retired) = poll_credit(
                &mut queue.pending,
                &mut queue.next,
                &mut waiter.ticket,
                free,
                Waker::noop().clone(),
            );
            drop(state);
            let _delivery = Delivery(stage_lease(&mut waiter.pool, ready));
            drop(retired);
            panic!("observer disposal");
        }));
        assert!(failed.is_err());
        assert!(waiter.pool.is_none() && waiter.ticket.is_none());
        drop(waiter);
        assert_eq!(semaphore.available_permits(), 0);
        let Poll::Ready(credit) = Pin::new(&mut peer).poll(&mut cx) else {
            panic!("failed to transfer the staged credit")
        };
        drop(peer);
        drop(credit);
        assert_eq!(semaphore.available_permits(), 1);
    }

    #[test]
    fn failed_retirement_and_peer_wake_still_allow_selected_cancellation() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Observer(Arc<AtomicUsize>);
        impl std::task::Wake for Observer {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        impl Drop for Observer {
            fn drop(&mut self) {
                panic!("retirement");
            }
        }
        struct Peer(AtomicUsize);
        impl std::task::Wake for Peer {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
                panic!("forward");
            }
        }

        let semaphore = Semaphore::new(1);
        let held = semaphore.try_acquire().unwrap();
        let mut first = semaphore.acquire();
        let mut second = semaphore.acquire();
        let mut last = semaphore.acquire();
        let mut cx = Context::from_waker(Waker::noop());
        let peer = Arc::new(Peer(AtomicUsize::new(0)));
        let wake = Waker::from(peer.clone());
        let mut peer_cx = Context::from_waker(&wake);
        assert!(Pin::new(&mut first).poll(&mut cx).is_pending());
        assert!(Pin::new(&mut second).poll(&mut peer_cx).is_pending());
        assert!(Pin::new(&mut last).poll(&mut cx).is_pending());
        drop(held);

        // Supply the last strong reference directly to the poll step.
        // A normal Context would keep an extra reference during retirement.
        let calls = Arc::new(AtomicUsize::new(0));
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let next = Waker::from(Arc::new(Observer(calls.clone())));
            let mut state = semaphore.0.lock().unwrap();
            let Pool { free, queue, .. } = &mut *state;
            let (ready, old) = poll_credit(
                &mut queue.pending,
                &mut queue.next,
                &mut first.ticket,
                free,
                next,
            );
            drop(state);
            let _delivery = Delivery(stage_lease(&mut first.pool, ready));
            retire_observer(old);
        }));
        let failure = failed.unwrap_err();
        assert_eq!(failure.downcast_ref::<&str>(), Some(&"retirement"));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(peer.0.load(Ordering::Relaxed), 1);
        drop(first);
        assert!(Pin::new(&mut last).poll(&mut cx).is_pending());
        drop(second);
        assert!(semaphore.try_acquire().is_none());
        let Poll::Ready(permit) = Pin::new(&mut last).poll(&mut cx) else {
            panic!("lost returned permit")
        };
        drop(permit);
        assert_eq!(semaphore.available_permits(), 1);
    }

    fn exhausted(f: impl FnOnce()) {
        crate::coop::scoped(|| {
            for _ in 0..crate::coop::DEFAULT_BUDGET {
                crate::coop::spend();
            }
            f();
        });
    }

    #[test]
    fn budget_deferral_precedes_registration() {
        let semaphore = Semaphore::new(1);
        let mut first = semaphore.acquire();
        let mut cx = Context::from_waker(Waker::noop());
        exhausted(|| assert!(Pin::new(&mut first).poll(&mut cx).is_pending()));
        assert!(first.ticket.is_none());
        let held = semaphore.try_acquire().unwrap();
        exhausted(|| assert!(Pin::new(&mut first).poll(&mut cx).is_pending()));
        assert!(first.ticket.is_some());
        drop(held);
        assert!(semaphore.try_acquire().is_none());
        drop(first);
        assert_eq!(semaphore.available_permits(), 1);
    }

    #[test]
    fn exhausted_selected_waiter_finishes_without_barging() {
        let semaphore = Semaphore::new(1);
        let permit = semaphore.try_acquire().unwrap();
        let mut first = semaphore.acquire();
        let mut second = semaphore.acquire();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Pin::new(&mut first).poll(&mut cx).is_pending());
        assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
        drop(permit);
        exhausted(|| {
            let Poll::Ready(owned) = Pin::new(&mut first).poll(&mut cx) else {
                panic!("delayed a selected credit")
            };
            assert!(semaphore.try_acquire().is_none());
            assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
            drop(owned);
        });
        let Poll::Ready(grant) = Pin::new(&mut second).poll(&mut cx) else {
            panic!("lost forwarded credit")
        };
        drop(grant);
        assert_eq!(semaphore.available_permits(), 1);
    }

    #[test]
    fn exhausted_notify_waiters_still_register_and_refresh() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct Flag(AtomicBool);
        impl std::task::Wake for Flag {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let event = Notify::new();
        let mut first = event.notified();
        let mut second = event.notified();
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        let waker = Waker::from(flag.clone());
        let mut cx = Context::from_waker(Waker::noop());
        exhausted(|| {
            assert!(Pin::new(&mut first).poll(&mut cx).is_pending());
            assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
            let mut fresh = Context::from_waker(&waker);
            assert!(Pin::new(&mut first).poll(&mut fresh).is_pending());
            assert!(!flag.0.load(Ordering::Relaxed));
            event.notify_one();
            assert!(flag.0.load(Ordering::Relaxed));
            assert!(Pin::new(&mut first).poll(&mut cx).is_ready());
        });
        assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
    }
}
