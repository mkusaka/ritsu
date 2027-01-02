//! Ownership moves in FIFO order without keeping a blocking lock across user
//! code. Readers share the value through an Arc.
use crate::sys::sync::Mutex as Cell;
use std::{
    ops::{Deref, DerefMut},
    // Callers pass this Arc, see lock_owned.
    sync::Arc,
};

#[path = "lock_steps.rs"]
mod lock_steps;
use lock_steps::restore;
#[path = "guard_steps.rs"]
mod guard_steps;
use guard_steps::{edit_slot, restore_guard, take_slot, view_slot};
#[path = "share_steps.rs"]
mod share_steps;
use share_steps::{admit, cancel_share, fits, poll_share, return_share, try_share};

use crate::primitives::{wait_steps, RegisteredTickets, Ticket};
#[cfg(feature = "runtime-debug")]
use crate::runtime_debug::locks::{Attempt, Hold, Kind, Resource};
#[cfg(feature = "runtime-debug")]
type DebugHold = Hold;
#[cfg(not(feature = "runtime-debug"))]
type DebugHold = ();
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

// Leaking a guard keeps the value from the lock for good. The accessors that
// bypass locking have nothing to return then.
const FORGOTTEN: &str = "a guard of this lock was forgotten";

// The value has its own allocation. A guard takes the box out of the slot, so
// ownership still moves with the lock while the value stays where it is.
struct State<T> {
    data: Option<Box<T>>,
    queue: RegisteredTickets,
    reserved: bool,
}
/// A mutual exclusion lock whose guard can be held across an await.
///
/// Waiters acquire it in the order of their first pending poll, and new
/// callers cannot overtake them. There is no poisoning. If a task panics
/// while holding the guard, the next owner sees the value as it was left.
///
/// The value lives in its own allocation. Locking hands over a pointer to it, so
/// the cost does not depend on the size of `T` and its address does not change.
/// Forgetting a guard leaks the value. Later locks then wait forever.
///
/// ```
/// use ritsu::{future, sync::Mutex, LocalExecutor};
///
/// let counter = Mutex::new(0);
/// let add = |n| {
///     let counter = &counter;
///     async move {
///         let mut value = counter.lock().await;
///         ritsu::coop::yield_now().await;
///         *value += n;
///     }
/// };
/// LocalExecutor::new().run_until(future::join(add(1), add(2)));
/// assert_eq!(counter.into_inner(), 3);
/// ```
pub struct Mutex<T>(
    Cell<State<T>>,
    #[cfg(feature = "runtime-debug")] std::sync::atomic::AtomicU64,
    #[cfg(feature = "runtime-debug")] Resource,
);
impl<T> Mutex<T> {
    /// Create an unlocked mutex.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn new(value: T) -> Self {
        Self(
            Cell::new(State {
                data: Some(Box::new(value)),
                queue: RegisteredTickets::default(),
                reserved: false,
            }),
            #[cfg(feature = "runtime-debug")]
            std::sync::atomic::AtomicU64::new(0),
            #[cfg(feature = "runtime-debug")]
            Resource::new(Kind::Mutex),
        )
    }
    /// Wait for the lock. The future joins the queue on its first pending poll.
    /// Locking again while holding the guard deadlocks.
    ///
    /// The lock goes to the oldest waiter. If that future is then only kept, neither polled
    /// nor dropped, nobody else gets the lock. Drop a pending lock call, instead of keeping
    /// it across other work.
    #[inline(always)]
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn lock(&self) -> Lock<'_, T> {
        self.lock_at(
            #[cfg(feature = "runtime-debug")]
            std::panic::Location::caller(),
        )
    }

    #[inline(always)]
    fn lock_at(
        &self,
        #[cfg(feature = "runtime-debug")] site: &'static std::panic::Location<'static>,
    ) -> Lock<'_, T> {
        Lock {
            lock: self,
            ticket: None,
            done: false,
            #[cfg(feature = "runtime-debug")]
            attempt: Attempt::new(site),
        }
    }
    /// Take the lock if it is free and not reserved for a waiter.
    #[inline(always)]
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let guard = self.try_lock_raw()?;
        #[cfg(feature = "runtime-debug")]
        let guard = guard.observed(self.2.acquired());
        Some(guard)
    }

    #[inline(always)]
    fn try_lock_raw(&self) -> Option<MutexGuard<'_, T>> {
        let mut state = self.0.lock().unwrap();
        let reserved = state.reserved;
        let value = crate::primitives::try_lock_slot(&mut state.data, reserved)?;
        #[cfg(feature = "runtime-debug")]
        self.debug_owner(crate::runtime_debug::current_task());
        Some(MutexGuard {
            lock: self,
            value: Some(value),
            #[cfg(feature = "runtime-debug")]
            debug: Hold::default(),
        })
    }
    /// Like [`Mutex::lock`], but the guard keeps the mutex alive through the
    /// `Arc` instead of borrowing it, so it can move into a spawned task.
    ///
    /// The call joins the queue on its first pending poll. Dropping it leaves the
    /// queue, or passes on the lock if it was already reserved for the call.
    ///
    /// ```
    /// use ritsu::{sync::Mutex, LocalExecutor};
    /// use std::sync::Arc;
    ///
    /// let log = Arc::new(Mutex::new(Vec::new()));
    /// let mut guard = LocalExecutor::new().run_until(log.clone().lock_owned());
    /// std::thread::spawn(move || guard.push("done")).join().unwrap();
    /// assert_eq!(*log.try_lock().unwrap(), ["done"]);
    /// ```
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn lock_owned(self: Arc<Self>) -> impl Future<Output = OwnedMutexGuard<T>> {
        let lock = GuardOwner(Some(self));
        #[cfg(feature = "runtime-debug")]
        let site = std::panic::Location::caller();
        async move {
            let (value, _debug) = lock
                .lock_at(
                    #[cfg(feature = "runtime-debug")]
                    site,
                )
                .await
                .into_value();
            OwnedMutexGuard {
                lock,
                value,
                #[cfg(feature = "runtime-debug")]
                debug: _debug,
            }
        }
    }
    /// Take the lock as [`Mutex::lock_owned`] does if it is free and not reserved
    /// for a waiter. Otherwise the `Arc` is dropped.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_lock_owned(self: Arc<Self>) -> Option<OwnedMutexGuard<T>> {
        let lock = GuardOwner(Some(self));
        let (value, _debug) = lock.try_lock()?.into_value();
        Some(OwnedMutexGuard {
            lock,
            value,
            #[cfg(feature = "runtime-debug")]
            debug: _debug,
        })
    }
    #[cfg(feature = "runtime-debug")]
    fn debug_owner(&self, id: u64) {
        self.1.store(id, std::sync::atomic::Ordering::Relaxed);
    }

    // Return the value of a guard and select the oldest waiter. The waker runs
    // after the state is unlocked.
    #[inline(always)]
    fn release(&self, value: &mut Option<Box<T>>) {
        let mut state = self.0.lock().unwrap();
        #[cfg(feature = "runtime-debug")]
        self.debug_owner(0);
        restore_guard(&mut state.data, value);
        if state.queue.is_empty() {
            return;
        }
        let State {
            queue, reserved, ..
        } = &mut *state;
        let wake = queue.select_lock(reserved);
        drop(state);
        if let Some(waker) = wake {
            #[cfg(feature = "runtime-debug")]
            let _source = crate::runtime_debug::from(crate::runtime_debug::Event::Lock, 0);
            crate::primitives::wake_selected(waker);
        }
    }
    /// Consume the mutex and return the value.
    ///
    /// # Panics
    /// Panics if a guard was forgotten.
    pub fn into_inner(self) -> T {
        let data = self.0.into_inner().unwrap().data;
        assert!(data.is_some(), "{FORGOTTEN}");
        *take_slot(data)
    }
    /// Access the value without locking, using the exclusive borrow.
    ///
    /// # Panics
    /// Panics if a guard was forgotten.
    pub fn get_mut(&mut self) -> &mut T {
        let data = &mut self.0.get_mut().unwrap().data;
        assert!(data.is_some(), "{FORGOTTEN}");
        edit_slot(data).as_mut()
    }
}
impl<T: Default> Default for Mutex<T> {
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    fn default() -> Self {
        Self::new(T::default())
    }
}
/// The future returned by [`Mutex::lock`]. Dropping it leaves the queue. If the
/// lock was already reserved for it, the reservation passes to the next waiter.
///
/// # Panics
/// Panics if polled again after completing.
#[must_use]
pub struct Lock<'a, T> {
    lock: &'a Mutex<T>,
    ticket: Option<Ticket>,
    done: bool,
    #[cfg(feature = "runtime-debug")]
    attempt: Attempt,
}
impl<'a, T> Future for Lock<'a, T> {
    type Output = MutexGuard<'a, T>;
    #[inline(always)]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        assert!(!this.done, "lock future polled after completion");
        if this.ticket.is_none() && !crate::coop::exhausted() {
            if let Some(guard) = this.lock.try_lock_raw() {
                this.done = true;
                crate::coop::spend();
                #[cfg(feature = "runtime-debug")]
                let guard = guard.observed(this.attempt.acquired(&this.lock.2));
                return Poll::Ready(guard);
            }
        }
        let result = this.contended(cx);
        if result.is_ready() {
            this.done = true;
        }
        #[cfg(feature = "runtime-debug")]
        let result = result.map(|guard| guard.observed(this.attempt.acquired(&this.lock.2)));
        #[cfg(feature = "runtime-debug")]
        if result.is_pending() {
            if this.ticket.is_some() {
                this.attempt.pending(&this.lock.2);
            }
            crate::runtime_debug::waiting_at(
                crate::runtime_debug::Wait::Lock {
                    acquired_by: this.lock.1.load(std::sync::atomic::Ordering::Relaxed),
                },
                Some(this.attempt.site()),
            );
        }
        result
    }
}
impl<'a, T> Lock<'a, T> {
    #[cold]
    fn contended(&mut self, cx: &mut Context<'_>) -> Poll<MutexGuard<'a, T>> {
        let this = self;
        // A reserved waiter can take the payload without cloning or
        // discarding a waker. If its observer changed, release the lock
        // before cloning and let poll_lock recheck for a racing grant.
        if this.ticket.is_some() {
            let mut state = this.lock.0.lock().unwrap();
            let State {
                data,
                reserved,
                queue,
            } = &mut *state;
            let (value, prior) = queue.claim_lock(data, reserved, &mut this.ticket);
            if prior.is_some_and(|old| old.will_wake(cx.waker())) {
                return Poll::Pending;
            }
            if let Some(value) = value {
                #[cfg(feature = "runtime-debug")]
                this.lock.debug_owner(crate::runtime_debug::current_task());
                crate::coop::spend();
                return Poll::Ready(MutexGuard {
                    lock: this.lock,
                    value: Some(value),
                    #[cfg(feature = "runtime-debug")]
                    debug: Hold::default(),
                });
            }
        }
        let next = cx.waker().clone();
        let mut state = this.lock.0.lock().unwrap();
        let State {
            data,
            reserved,
            queue,
        } = &mut *state;
        // Check after cloning. An exhausted first poll still registers if
        // blocked. A selected ticket already owns the reservation.
        let available = data.is_some() && !*reserved;
        if this.ticket.is_none() && available && crate::coop::exhausted() {
            drop(state);
            crate::primitives::retire_committed(Some(next));
            return crate::coop::defer(cx);
        }
        let (value, old) = queue.poll_lock(data, reserved, &mut this.ticket, next);
        #[cfg(feature = "runtime-debug")]
        if value.is_some() {
            this.lock.debug_owner(crate::runtime_debug::current_task());
        }
        drop(state);
        let result = match value {
            None => Poll::Pending,
            Some(value) => Poll::Ready(MutexGuard {
                lock: this.lock,
                value: Some(value),
                #[cfg(feature = "runtime-debug")]
                debug: Hold::default(),
            }),
        };
        if result.is_ready() {
            crate::coop::spend();
        }
        // A guard must already own any value if observer destruction unwinds.
        crate::primitives::retire_observer(old);
        result
    }
}
impl<T> Drop for Lock<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.ticket.is_some() {
            let mut state = self.lock.0.lock().unwrap();
            let State {
                queue, reserved, ..
            } = &mut *state;
            let (removed, wake) = queue.cancel_lock(reserved, &mut self.ticket);
            drop(state);
            if let Some(waker) = wake {
                crate::primitives::wake_selected(waker);
            }
            crate::primitives::retire_observer(removed);
        }
    }
}
/// Exclusive access to the value. Dropping it unlocks the mutex and wakes the
/// oldest waiter.
#[must_use]
pub struct MutexGuard<'a, T> {
    lock: &'a Mutex<T>,
    value: Option<Box<T>>,
    #[cfg(feature = "runtime-debug")]
    debug: Hold,
}
impl<'a, T> MutexGuard<'a, T> {
    pub(super) fn source(&self) -> &'a Mutex<T> {
        self.lock
    }
    // The caller now owns the lock. Only a borrow and None are forgotten.
    fn into_value(mut self) -> (Option<Box<T>>, DebugHold) {
        let value = lock_steps::withdraw(&mut self.value);
        #[cfg(feature = "runtime-debug")]
        let debug = std::mem::take(&mut self.debug);
        std::mem::forget(self);
        #[cfg(feature = "runtime-debug")]
        return (value, debug);
        #[cfg(not(feature = "runtime-debug"))]
        (value, ())
    }

    #[cfg(feature = "runtime-debug")]
    fn observed(mut self, debug: Hold) -> Self {
        self.debug = debug;
        self
    }
}
impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value).as_ref()
    }
}
impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        edit_slot(&mut self.value).as_mut()
    }
}
impl<T> Drop for MutexGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "runtime-debug")]
        self.debug.release();
        self.lock.release(&mut self.value);
    }
}

// A last owner can run the user payload destructor. Keep it through
// restoration, permit handoff and any reentrant callbacks. Only contain
// a destructor failure if the thread is already leaving another panic.
struct GuardOwner<L>(Option<Arc<L>>);

impl<L> Deref for GuardOwner<L> {
    type Target = L;

    fn deref(&self) -> &L {
        view_slot(&self.0).as_ref()
    }
}

impl<L> Drop for GuardOwner<L> {
    fn drop(&mut self) {
        if let Some(owner) = guard_steps::take_on_panic(&mut self.0, std::thread::panicking()) {
            let _ = crate::blocking::isolated(|| drop(owner));
        }
    }
}

/// Exclusive access to the value of a mutex in an `Arc`, returned by
/// [`Mutex::lock_owned`]. Dropping it unlocks the mutex and wakes the oldest
/// waiter.
#[must_use]
pub struct OwnedMutexGuard<T> {
    lock: GuardOwner<Mutex<T>>,
    value: Option<Box<T>>,
    #[cfg(feature = "runtime-debug")]
    debug: Hold,
}
impl<T> Deref for OwnedMutexGuard<T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value).as_ref()
    }
}
impl<T> DerefMut for OwnedMutexGuard<T> {
    fn deref_mut(&mut self) -> &mut T {
        edit_slot(&mut self.value).as_mut()
    }
}
impl<T> Drop for OwnedMutexGuard<T> {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "runtime-debug")]
        self.debug.release();
        self.lock.release(&mut self.value);
    }
}

struct Shared<T> {
    // Every reader has a clone, which it drops before it returns its share. So a
    // writer that has the only share takes the only handle and can change the
    // value in place. No access needs a second lock.
    value: Option<Arc<T>>,
    // Shares that were given, also to futures that were not polled since.
    readers: usize,
    writer: bool,
    // Readers and writers in the order in which they came, true for a writer.
    // Whenever this lock is free, the first one cannot get a share.
    queue: BTreeMap<Ticket, (bool, Waker)>,
    next: Ticket,
}
impl<T> Shared<T> {
    // A call that has its share takes the handle that goes with it.
    fn handle(&mut self, write: bool) -> Option<Arc<T>> {
        if write {
            lock_steps::withdraw(&mut self.value)
        } else {
            Some(view_slot(&self.value).clone())
        }
    }
    fn is_open(&self, write: bool) -> bool {
        self.queue.is_empty() && fits(write, self.readers, self.writer)
    }
    fn try_enter(&mut self, write: bool) -> Option<Arc<T>> {
        let Self {
            queue,
            readers,
            writer,
            ..
        } = self;
        if !try_share(queue, readers, writer, write) {
            return None;
        }
        self.handle(write)
    }
    // Call before the end of each section that returned a share or removed a
    // waiter, and wake these after it.
    fn settle(&mut self) -> Admitted {
        let mut admitted = Admitted::default();
        while let Some(waker) = admit(&mut self.queue, &mut self.readers, &mut self.writer) {
            admitted.push(waker, self.queue.len());
        }
        admitted
    }
}

// Observers of calls that were given a share, woken by the drop of this, also while a
// panic unwinds. Mostly one, which needs no allocation. Drop it without the lock.
#[derive(Default)]
struct Admitted {
    first: Option<Waker>,
    more: Vec<Waker>,
}
impl Admitted {
    // At most `left` others can follow.
    fn push(&mut self, waker: Waker, left: usize) {
        if self.first.is_none() {
            self.first = Some(waker);
        } else {
            if self.more.is_empty() {
                self.more.reserve_exact(left + 1);
            }
            self.more.push(waker);
        }
    }
}
impl Drop for Admitted {
    #[inline]
    fn drop(&mut self) {
        let Some(first) = self.first.take() else {
            return;
        };
        if self.more.is_empty() {
            crate::primitives::wake_selected(first);
        } else {
            let more = std::mem::take(&mut self.more);
            crate::primitives::wake_batch([first].into_iter().chain(more));
        }
    }
}

/// A lock allowing many readers or one writer, held across awaits.
///
/// Readers and writers queue in one FIFO order. Once a writer waits, later
/// readers wait behind it, so writers are not starved. When a writer leaves, all
/// readers up to the next writer get their share together. There is no poisoning,
/// as with [`Mutex`]. Forgetting a guard blocks later writers forever, and a
/// forgotten write guard also blocks readers.
///
/// A share goes to the oldest waiter. If that future is then only kept, neither polled nor
/// dropped, it still holds its share: a read keeps writers out, and a write keeps out
/// everybody. Drop a pending call, instead of keeping it across other work.
///
/// # Deadlock on recursive reads
/// A task must not await a second read while it holds a read guard of the same
/// lock. If a writer queued in between, the writer waits for the first guard and
/// the second read waits for the writer. [`RwLock::try_read`] returns None in
/// that case. Pass the guard or a reference down instead of locking again.
///
/// ```
/// use ritsu::{sync::RwLock, LocalExecutor};
///
/// let config = RwLock::new(vec!["a"]);
/// LocalExecutor::new().run_until(async {
///     {
///         let first = config.read().await;
///         let second = config.read().await;
///         assert_eq!(*first, *second);
///         assert!(config.try_write().is_none());
///     }
///     config.write().await.push("b");
///     assert_eq!(*config.read().await, ["a", "b"]);
/// });
/// ```
pub struct RwLock<T>(Cell<Shared<T>>, #[cfg(feature = "runtime-debug")] Resource);

// A share and the handle that goes with it, until it is dropped.
struct Share<'a, T> {
    lock: &'a RwLock<T>,
    write: bool,
    value: Option<Arc<T>>,
    #[cfg(feature = "runtime-debug")]
    debug: Hold,
}
impl<T> Drop for Share<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "runtime-debug")]
        self.debug.release();
        self.lock.leave(self.write, &mut self.value);
    }
}

// The future of read and write.
struct Access<'a, T> {
    lock: &'a RwLock<T>,
    write: bool,
    ticket: Option<Ticket>,
    #[cfg(feature = "runtime-debug")]
    attempt: Attempt,
}
impl<'a, T> Future for Access<'a, T> {
    type Output = Share<'a, T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let (lock, write) = (this.lock, this.write);
        #[cfg(feature = "runtime-debug")]
        let attempt = &mut this.attempt;
        let share = |value| Share {
            lock,
            write,
            value,
            #[cfg(feature = "runtime-debug")]
            debug: Hold::default(),
        };
        if this.ticket.is_none() {
            let mut data = lock.0.lock().unwrap();
            if data.is_open(write) {
                if crate::coop::exhausted() {
                    drop(data);
                    return crate::coop::defer(cx);
                }
                let value = data.try_enter(write);
                drop(data);
                crate::coop::spend();
                let share = share(value);
                #[cfg(feature = "runtime-debug")]
                let share = share.observed(attempt.acquired(&lock.1));
                return Poll::Ready(share);
            }
        }
        let next = cx.waker().clone();
        let mut data = lock.0.lock().unwrap();
        // Cloning the waker may have spent the budget or let the others leave. A
        // call that was served owns its share and must not be put off.
        if this.ticket.is_none() && crate::coop::exhausted() && data.is_open(write) {
            drop(data);
            crate::primitives::retire_committed(Some(next));
            return crate::coop::defer(cx);
        }
        let Shared {
            queue,
            next: last,
            readers,
            writer,
            ..
        } = &mut *data;
        let (ready, old) = poll_share(queue, last, &mut this.ticket, readers, writer, write, next);
        let entered = ready.then(|| data.handle(write));
        drop(data);
        // The share comes back if the destructor of the observer panics.
        let entered = entered.map(share);
        if ready {
            crate::coop::spend();
        }
        crate::primitives::retire_observer(old);
        #[cfg(feature = "runtime-debug")]
        let entered = entered.map(|share| share.observed(attempt.acquired(&lock.1)));
        #[cfg(feature = "runtime-debug")]
        if this.ticket.is_some() {
            attempt.pending(&lock.1);
        }
        entered.map_or(Poll::Pending, Poll::Ready)
    }
}
// Removing a queued writer can admit readers even while another reader
// holds the lock. Retire the writer last, also if a reader's wake panics.
struct RetireAfterAdmission(Option<Waker>);
impl Drop for RetireAfterAdmission {
    fn drop(&mut self) {
        crate::primitives::retire_observer(self.0.take());
    }
}

impl<T> Drop for Access<'_, T> {
    fn drop(&mut self) {
        if self.ticket.is_none() {
            return;
        }
        let mut data = self.lock.0.lock().unwrap();
        let Shared {
            queue,
            readers,
            writer,
            ..
        } = &mut *data;
        let old = cancel_share(queue, &mut self.ticket, readers, writer, self.write);
        let admitted = data.settle();
        drop(data);
        let retired = RetireAfterAdmission(old);
        drop(admitted);
        drop(retired);
    }
}

impl<T> RwLock<T> {
    /// Create an unlocked lock.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn new(value: T) -> Self {
        Self(
            Cell::new(Shared {
                value: Some(Arc::new(value)),
                readers: 0,
                writer: false,
                queue: BTreeMap::new(),
                next: 0,
            }),
            #[cfg(feature = "runtime-debug")]
            Resource::new(Kind::RwLock),
        )
    }
    /// Wait for shared access. Dropping a pending call leaves the queue. See
    /// [the deadlock on recursive reads](RwLock#deadlock-on-recursive-reads).
    #[cfg(not(feature = "runtime-debug"))]
    pub async fn read(&self) -> RwLockReadGuard<'_, T> {
        RwLockReadGuard(self.access(false).await)
    }
    /// Wait for shared access. Dropping a pending call leaves the queue.
    #[cfg(feature = "runtime-debug")]
    #[track_caller]
    pub fn read(&self) -> impl Future<Output = RwLockReadGuard<'_, T>> {
        let access = self.access(false, std::panic::Location::caller());
        async move { RwLockReadGuard(access.await) }
    }
    fn access(
        &self,
        write: bool,
        #[cfg(feature = "runtime-debug")] site: &'static std::panic::Location<'static>,
    ) -> Access<'_, T> {
        Access {
            lock: self,
            write,
            ticket: None,
            #[cfg(feature = "runtime-debug")]
            attempt: Attempt::new(site),
        }
    }
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    fn try_access(&self, write: bool) -> Option<Share<'_, T>> {
        #[cfg(feature = "runtime-debug")]
        let site = std::panic::Location::caller();
        let value = self.0.lock().unwrap().try_enter(write);
        value.map(|value| Share {
            lock: self,
            write,
            value: Some(value),
            #[cfg(feature = "runtime-debug")]
            debug: Attempt::new(site).acquired(&self.1),
        })
    }
    /// Take shared access without waiting. Returns None while a writer holds the
    /// lock or waits for it.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_read(&self) -> Option<RwLockReadGuard<'_, T>> {
        self.try_access(false).map(RwLockReadGuard)
    }
    /// Take exclusive access without waiting. Returns None while any guard exists
    /// or anyone is queued.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_write(&self) -> Option<RwLockWriteGuard<'_, T>> {
        self.try_access(true).map(RwLockWriteGuard)
    }
    /// Wait for exclusive access. While waiting for existing readers to finish it
    /// already holds back new ones. Dropping a pending call lets them continue.
    #[cfg(not(feature = "runtime-debug"))]
    pub async fn write(&self) -> RwLockWriteGuard<'_, T> {
        RwLockWriteGuard(self.access(true).await)
    }
    /// Wait for exclusive access, holding back new readers while queued.
    #[cfg(feature = "runtime-debug")]
    #[track_caller]
    pub fn write(&self) -> impl Future<Output = RwLockWriteGuard<'_, T>> {
        let access = self.access(true, std::panic::Location::caller());
        async move { RwLockWriteGuard(access.await) }
    }
    /// Like [`RwLock::read`], but the guard keeps the lock alive through the
    /// `Arc` instead of borrowing it, so it can move into a spawned task.
    ///
    /// It waits in the same queue and follows the same rules. Dropping a
    /// pending call leaves the queue. The warning about [recursive
    /// reads](RwLock#deadlock-on-recursive-reads) applies as well.
    ///
    /// ```
    /// use ritsu::{sync::RwLock, LocalExecutor};
    /// use std::sync::Arc;
    ///
    /// let names = Arc::new(RwLock::new(vec!["a"]));
    /// let guard = LocalExecutor::new().run_until(names.clone().read_owned());
    /// let other = std::thread::spawn(move || guard.len());
    /// assert_eq!(names.try_read().unwrap().len(), other.join().unwrap());
    /// ```
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn read_owned(self: Arc<Self>) -> impl Future<Output = OwnedRwLockReadGuard<T>> {
        let lock = GuardOwner(Some(self));
        #[cfg(feature = "runtime-debug")]
        let site = std::panic::Location::caller();
        async move {
            let (value, _debug) = lock
                .access(
                    false,
                    #[cfg(feature = "runtime-debug")]
                    site,
                )
                .await
                .into_value();
            OwnedRwLockReadGuard {
                lock,
                value,
                #[cfg(feature = "runtime-debug")]
                debug: _debug,
            }
        }
    }
    /// Take shared access as [`RwLock::read_owned`] does if [`RwLock::try_read`]
    /// would succeed. Otherwise the `Arc` is dropped.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_read_owned(self: Arc<Self>) -> Option<OwnedRwLockReadGuard<T>> {
        let lock = GuardOwner(Some(self));
        let (value, _debug) = lock.try_access(false)?.into_value();
        Some(OwnedRwLockReadGuard {
            lock,
            value,
            #[cfg(feature = "runtime-debug")]
            debug: _debug,
        })
    }
    /// Like [`RwLock::write`], but the guard keeps the lock alive through the
    /// `Arc` instead of borrowing it, so it can move into a spawned task.
    ///
    /// It waits in the same queue, and holds back new readers while it waits
    /// for existing ones. Dropping a pending call lets them continue.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn write_owned(self: Arc<Self>) -> impl Future<Output = OwnedRwLockWriteGuard<T>> {
        let lock = GuardOwner(Some(self));
        #[cfg(feature = "runtime-debug")]
        let site = std::panic::Location::caller();
        async move {
            let (value, _debug) = lock
                .access(
                    true,
                    #[cfg(feature = "runtime-debug")]
                    site,
                )
                .await
                .into_value();
            OwnedRwLockWriteGuard {
                lock,
                value,
                #[cfg(feature = "runtime-debug")]
                debug: _debug,
            }
        }
    }
    /// Take exclusive access as [`RwLock::write_owned`] does if
    /// [`RwLock::try_write`] would succeed. Otherwise the `Arc` is dropped.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_write_owned(self: Arc<Self>) -> Option<OwnedRwLockWriteGuard<T>> {
        let lock = GuardOwner(Some(self));
        let (value, _debug) = lock.try_access(true)?.into_value();
        Some(OwnedRwLockWriteGuard {
            lock,
            value,
            #[cfg(feature = "runtime-debug")]
            debug: _debug,
        })
    }
    // The end of a guard. A reader gives up its handle first, so that whoever
    // writes next finds the value unshared.
    #[inline(always)]
    fn leave(&self, write: bool, value: &mut Option<Arc<T>>) {
        if !write {
            drop(value.take());
        }
        let mut data = self.0.lock().unwrap();
        if write {
            restore_guard(&mut data.value, value);
        }
        let Shared {
            readers, writer, ..
        } = &mut *data;
        return_share(write, readers, writer);
        let admitted = data.settle();
        drop(data);
        drop(admitted);
    }
    /// Access the value without locking, using the exclusive borrow.
    ///
    /// # Panics
    /// Panics if a guard was forgotten.
    pub fn get_mut(&mut self) -> &mut T {
        let value = &mut self.0.get_mut().unwrap().value;
        assert!(value.is_some(), "{FORGOTTEN}");
        Arc::get_mut(edit_slot(value)).expect(FORGOTTEN)
    }
    /// Consume the lock and return the value.
    ///
    /// # Panics
    /// Panics if a guard was forgotten.
    pub fn into_inner(self) -> T {
        let value = self.0.into_inner().unwrap().value;
        assert!(value.is_some(), "{FORGOTTEN}");
        Arc::into_inner(take_slot(value)).expect(FORGOTTEN)
    }
}
impl<T: Default> Default for RwLock<T> {
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    fn default() -> Self {
        Self::new(T::default())
    }
}
/// Shared access to the value. Dropping the last one lets a waiting writer
/// proceed.
#[must_use]
pub struct RwLockReadGuard<'a, T>(Share<'a, T>);
impl<T> Share<'_, T> {
    // The caller now owns the access. Only a borrow and None are forgotten.
    fn into_value(mut self) -> (Option<Arc<T>>, DebugHold) {
        let value = lock_steps::withdraw(&mut self.value);
        #[cfg(feature = "runtime-debug")]
        let debug = std::mem::take(&mut self.debug);
        std::mem::forget(self);
        #[cfg(feature = "runtime-debug")]
        return (value, debug);
        #[cfg(not(feature = "runtime-debug"))]
        (value, ())
    }

    #[cfg(feature = "runtime-debug")]
    fn observed(mut self, debug: Hold) -> Self {
        self.debug = debug;
        self
    }
}
impl<T> Deref for RwLockReadGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.0.value).as_ref()
    }
}
/// Exclusive access to the value. Dropping it releases the lock to the next
/// task in the queue.
#[must_use]
pub struct RwLockWriteGuard<'a, T>(Share<'a, T>);
impl<T> Deref for RwLockWriteGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.0.value).as_ref()
    }
}
impl<T> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::get_mut(edit_slot(&mut self.0.value)).unwrap()
    }
}

/// Shared access to the value of a lock in an `Arc`, returned by
/// [`RwLock::read_owned`]. Dropping the last one lets a waiting writer proceed.
#[must_use]
pub struct OwnedRwLockReadGuard<T> {
    lock: GuardOwner<RwLock<T>>,
    value: Option<Arc<T>>,
    #[cfg(feature = "runtime-debug")]
    debug: Hold,
}
impl<T> Deref for OwnedRwLockReadGuard<T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value).as_ref()
    }
}
impl<T> Drop for OwnedRwLockReadGuard<T> {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "runtime-debug")]
        self.debug.release();
        self.lock.leave(false, &mut self.value);
    }
}

/// Exclusive access to the value of a lock in an `Arc`, returned by
/// [`RwLock::write_owned`]. Dropping it releases the lock to the next task in
/// the queue.
#[must_use]
pub struct OwnedRwLockWriteGuard<T> {
    lock: GuardOwner<RwLock<T>>,
    value: Option<Arc<T>>,
    #[cfg(feature = "runtime-debug")]
    debug: Hold,
}
impl<T> Deref for OwnedRwLockWriteGuard<T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value).as_ref()
    }
}
impl<T> DerefMut for OwnedRwLockWriteGuard<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::get_mut(edit_slot(&mut self.value)).unwrap()
    }
}
impl<T> Drop for OwnedRwLockWriteGuard<T> {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "runtime-debug")]
        self.debug.release();
        self.lock.leave(true, &mut self.value);
    }
}

#[test]
fn reader_batch_reserves_space_for_the_remaining_admissions() {
    let mut batch = Admitted::default();
    batch.push(Waker::noop().clone(), 2);
    batch.push(Waker::noop().clone(), 1);
    assert!(batch.more.capacity() >= 2);
}

#[test]
fn reader_count_cannot_wrap() {
    assert!(fits(false, usize::MAX - 1, false));
    assert!(!fits(false, usize::MAX, false));
}
