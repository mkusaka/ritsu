//! A FIFO turnstile transfers exclusive ownership without keeping a
//! blocking lock across user code. Readers share immutable Arc snapshots.
use super::{OwnedPermit, Semaphore};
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
use verus_async::waiter::{self, claim};
#[path = "drain_steps.rs"]
mod drain_steps;
use drain_steps::{add_reader, finish_reader, reserve, wait_writer};

use crate::primitives::{RegisteredTickets, Ticket};
use std::{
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
pub struct Mutex<T>(Cell<State<T>>);
impl<T> Mutex<T> {
    /// Create an unlocked mutex.
    pub fn new(value: T) -> Self {
        Self(Cell::new(State {
            data: Some(Box::new(value)),
            queue: RegisteredTickets::default(),
            reserved: false,
        }))
    }
    /// Wait for the lock. The future joins the queue on its first pending poll.
    /// Locking again while holding the guard deadlocks.
    ///
    /// The lock goes to the oldest waiter. If that future is then only kept, neither polled
    /// nor dropped, nobody else gets the lock. Drop a pending lock call, instead of keeping
    /// it across other work.
    #[inline(always)]
    pub fn lock(&self) -> Lock<'_, T> {
        Lock {
            lock: self,
            ticket: None,
            done: false,
        }
    }
    /// Take the lock if it is free and not reserved for a waiter.
    #[inline(always)]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let mut state = self.0.lock().unwrap();
        let reserved = state.reserved;
        Some(MutexGuard {
            lock: self,
            value: Some(crate::primitives::try_lock_slot(&mut state.data, reserved)?),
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
    pub fn lock_owned(self: Arc<Self>) -> impl Future<Output = OwnedMutexGuard<T>> {
        let lock = GuardOwner(Some(self));
        async move {
            let value = lock.lock().await.into_value();
            OwnedMutexGuard { lock, value }
        }
    }
    /// Take the lock as [`Mutex::lock_owned`] does if it is free and not reserved
    /// for a waiter. Otherwise the `Arc` is dropped.
    pub fn try_lock_owned(self: Arc<Self>) -> Option<OwnedMutexGuard<T>> {
        let lock = GuardOwner(Some(self));
        let value = lock.try_lock()?.into_value();
        Some(OwnedMutexGuard { lock, value })
    }
    // Return the value of a guard and select the oldest waiter. The waker runs
    // after the state is unlocked.
    #[inline(always)]
    fn release(&self, value: &mut Option<Box<T>>) {
        let mut state = self.0.lock().unwrap();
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
}
impl<'a, T> Future for Lock<'a, T> {
    type Output = MutexGuard<'a, T>;
    #[inline(always)]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        assert!(!this.done, "lock future polled after completion");
        if this.ticket.is_none() && !crate::coop::exhausted() {
            if let Some(guard) = this.lock.try_lock() {
                this.done = true;
                crate::coop::spend();
                return Poll::Ready(guard);
            }
        }
        let result = this.contended(cx);
        if result.is_ready() {
            this.done = true;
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
                crate::coop::spend();
                return Poll::Ready(MutexGuard {
                    lock: this.lock,
                    value: Some(value),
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
        drop(state);
        let result = match value {
            None => Poll::Pending,
            Some(value) => Poll::Ready(MutexGuard {
                lock: this.lock,
                value: Some(value),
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
            crate::primitives::retire_observer(removed);
            if let Some(waker) = wake {
                crate::primitives::wake_selected(waker);
            }
        }
    }
}
/// Exclusive access to the value. Dropping it unlocks the mutex and wakes the
/// oldest waiter.
#[must_use]
pub struct MutexGuard<'a, T> {
    lock: &'a Mutex<T>,
    value: Option<Box<T>>,
}
impl<'a, T> MutexGuard<'a, T> {
    pub(super) fn source(&self) -> &'a Mutex<T> {
        self.lock
    }
    // The caller now owns the lock. Only a borrow and None are forgotten.
    fn into_value(mut self) -> Option<Box<T>> {
        let value = lock_steps::withdraw(&mut self.value);
        std::mem::forget(self);
        value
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
        self.lock.release(&mut self.value);
    }
}

struct Shared<T> {
    value: Option<Arc<T>>,
    references: usize,
    writer: Option<Waker>,
}

/// A lock allowing many readers or one writer, held across awaits.
///
/// Readers and writers queue in one FIFO order. Once a writer waits, later
/// readers wait behind it, so writers are not starved. There is no poisoning,
/// as with [`Mutex`]. Forgetting a guard blocks later writers forever, and a
/// forgotten write guard also blocks readers.
///
/// The lock goes to the oldest waiter. If that future is then only kept, neither polled nor
/// dropped, all others wait, also readers behind a read. Drop a pending call, instead of
/// keeping it across other work.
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
pub struct RwLock<T> {
    gate: Semaphore,
    data: Cell<Shared<T>>,
}

// The pending writer owns the turnstile until its observer has been
// removed. No later writer can be registered when this future is dropped.
struct Drain<'a, T> {
    lock: &'a RwLock<T>,
    permit: Option<OwnedPermit>,
}

impl<'a, T> Future for Drain<'a, T> {
    type Output = RwLockWriteGuard<'a, T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut data = this.lock.data.lock().unwrap();
        let count = data.references;
        let value = if let Some(value) = reserve(&mut data.value, count) {
            value
        } else {
            if data
                .writer
                .as_ref()
                .is_some_and(|w| w.will_wake(cx.waker()))
            {
                return Poll::Pending;
            }
            // Cloning can release the last reader. Register only after a
            // locked recheck and retire the old observer outside the lock.
            drop(data);
            let next = cx.waker().clone();
            let mut data = this.lock.data.lock().unwrap();
            let (ready, old) = wait_writer(data.references, &mut data.writer, next);
            drop(data);
            crate::primitives::retire_observer(old);
            if !ready {
                return Poll::Pending;
            }
            this.lock.take_exclusive().unwrap()
        };
        Poll::Ready(RwLockWriteGuard {
            lock: this.lock,
            permit: lock_steps::withdraw(&mut this.permit),
            value: Some(value),
        })
    }
}

impl<T> Drop for Drain<'_, T> {
    fn drop(&mut self) {
        if self.permit.is_some() {
            let old = claim(&mut self.lock.data.lock().unwrap().writer);
            crate::primitives::retire_observer(old);
        }
    }
}

impl<T> RwLock<T> {
    /// Create an unlocked lock.
    pub fn new(value: T) -> Self {
        Self {
            gate: Semaphore::new(1),
            data: Cell::new(Shared {
                value: Some(Arc::new(value)),
                references: 1,
                writer: None,
            }),
        }
    }
    /// Wait for shared access. Dropping a pending call leaves the queue. See
    /// [the deadlock on recursive reads](RwLock#deadlock-on-recursive-reads).
    pub async fn read(&self) -> RwLockReadGuard<'_, T> {
        if !crate::coop::exhausted() {
            if let Some(reader) = self.try_read() {
                crate::coop::spend();
                return reader;
            }
        }
        // The gate decides under its mutex whether to defer a free take
        // or register behind a waiting writer, including at zero budget.
        let _turn = self.gate.acquire().await;
        self.reader()
    }
    /// Take shared access without waiting. Returns None while a writer holds the
    /// lock or anyone is queued.
    pub fn try_read(&self) -> Option<RwLockReadGuard<'_, T>> {
        self.gate.with_free_turn(|| self.reader())
    }
    // The free-turn fast path nests gate then data. Returning a write
    // guard releases the data mutex before dropping its gate permit.
    fn reader(&self) -> RwLockReadGuard<'_, T> {
        let mut state = self.data.lock().unwrap();
        let shared = view_slot(&state.value).clone();
        add_reader(&mut state.references);
        drop(state);
        RwLockReadGuard {
            lock: self,
            value: Some(shared),
        }
    }
    fn take_exclusive(&self) -> Option<Arc<T>> {
        let mut cell = self.data.lock().unwrap();
        let count = cell.references;
        reserve(&mut cell.value, count)
    }
    /// Take exclusive access without waiting. Returns None while any guard exists
    /// or anyone is queued.
    pub fn try_write(&self) -> Option<RwLockWriteGuard<'_, T>> {
        let (permit, value) = self.gate.try_acquire_if(|| self.take_exclusive())?;
        Some(RwLockWriteGuard {
            lock: self,
            value: Some(value),
            permit: Some(permit),
        })
    }
    /// Wait for exclusive access. While waiting for existing readers to finish it
    /// already holds back new ones. Dropping a pending call lets them continue.
    pub async fn write(&self) -> RwLockWriteGuard<'_, T> {
        let permit = self.gate.acquire().await;
        Drain {
            lock: self,
            permit: Some(permit),
        }
        .await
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
    pub fn read_owned(self: Arc<Self>) -> impl Future<Output = OwnedRwLockReadGuard<T>> {
        let lock = GuardOwner(Some(self));
        async move {
            let value = lock.read().await.into_shared();
            OwnedRwLockReadGuard { lock, value }
        }
    }
    /// Take shared access as [`RwLock::read_owned`] does if [`RwLock::try_read`]
    /// would succeed. Otherwise the `Arc` is dropped.
    pub fn try_read_owned(self: Arc<Self>) -> Option<OwnedRwLockReadGuard<T>> {
        let lock = GuardOwner(Some(self));
        let value = lock.try_read()?.into_shared();
        Some(OwnedRwLockReadGuard { lock, value })
    }
    /// Like [`RwLock::write`], but the guard keeps the lock alive through the
    /// `Arc` instead of borrowing it, so it can move into a spawned task.
    ///
    /// It waits in the same queue, and holds back new readers while it waits
    /// for existing ones. Dropping a pending call lets them continue.
    pub fn write_owned(self: Arc<Self>) -> impl Future<Output = OwnedRwLockWriteGuard<T>> {
        let lock = GuardOwner(Some(self));
        async move {
            let (permit, value) = lock.write().await.into_parts();
            OwnedRwLockWriteGuard {
                _permit: permit,
                lock,
                value,
            }
        }
    }
    /// Take exclusive access as [`RwLock::write_owned`] does if
    /// [`RwLock::try_write`] would succeed. Otherwise the `Arc` is dropped.
    pub fn try_write_owned(self: Arc<Self>) -> Option<OwnedRwLockWriteGuard<T>> {
        let lock = GuardOwner(Some(self));
        let (permit, value) = lock.try_write()?.into_parts();
        Some(OwnedRwLockWriteGuard {
            _permit: permit,
            lock,
            value,
        })
    }
    // Give up the reference of a reader before reporting it, so that a writer
    // finds the value unshared.
    #[inline(always)]
    fn leave(&self, value: &mut Option<Arc<T>>) {
        drop(value.take());
        let wake = {
            let mut data = self.data.lock().unwrap();
            let Shared {
                references, writer, ..
            } = &mut *data;
            finish_reader(references, writer)
        };
        if let Some(wake) = wake {
            crate::primitives::wake_selected(wake);
        }
    }
    // Return the value of a writer. Its permit must be dropped afterwards.
    #[inline(always)]
    fn put_back(&self, value: &mut Option<Arc<T>>) {
        restore_guard(&mut self.data.lock().unwrap().value, value);
    }
    /// Access the value without locking, using the exclusive borrow.
    ///
    /// # Panics
    /// Panics if a guard was forgotten.
    pub fn get_mut(&mut self) -> &mut T {
        let value = &mut self.data.get_mut().unwrap().value;
        assert!(value.is_some(), "{FORGOTTEN}");
        Arc::get_mut(edit_slot(value)).expect(FORGOTTEN)
    }
    /// Consume the lock and return the value.
    ///
    /// # Panics
    /// Panics if a guard was forgotten.
    pub fn into_inner(self) -> T {
        let value = self.data.into_inner().unwrap().value;
        assert!(value.is_some(), "{FORGOTTEN}");
        Arc::into_inner(take_slot(value)).expect(FORGOTTEN)
    }
}
impl<T: Default> Default for RwLock<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}
/// Shared access to the value. Dropping the last one lets a waiting writer
/// proceed.
#[must_use]
pub struct RwLockReadGuard<'a, T> {
    lock: &'a RwLock<T>,
    value: Option<Arc<T>>,
}
impl<T> RwLockReadGuard<'_, T> {
    // The caller now owns the access. Only a borrow and None are forgotten.
    fn into_shared(mut self) -> Option<Arc<T>> {
        let value = lock_steps::withdraw(&mut self.value);
        std::mem::forget(self);
        value
    }
}
impl<T> Deref for RwLockReadGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value).as_ref()
    }
}
impl<T> Drop for RwLockReadGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        self.lock.leave(&mut self.value);
    }
}
/// Exclusive access to the value. Dropping it releases the lock to the next
/// task in the queue.
#[must_use]
pub struct RwLockWriteGuard<'a, T> {
    lock: &'a RwLock<T>,
    value: Option<Arc<T>>,
    permit: Option<OwnedPermit>,
}
impl<T> RwLockWriteGuard<'_, T> {
    // The caller now owns the access. Only a borrow and None are forgotten.
    fn into_parts(mut self) -> (Option<OwnedPermit>, Option<Arc<T>>) {
        let parts = guard_steps::transfer_writer(&mut self.permit, &mut self.value);
        std::mem::forget(self);
        parts
    }
}
impl<T> Deref for RwLockWriteGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value).as_ref()
    }
}
impl<T> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::get_mut(edit_slot(&mut self.value)).unwrap()
    }
}
impl<T> Drop for RwLockWriteGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        self.lock.put_back(&mut self.value);
    }
}

/// Shared access to the value of a lock in an `Arc`, returned by
/// [`RwLock::read_owned`]. Dropping the last one lets a waiting writer proceed.
#[must_use]
pub struct OwnedRwLockReadGuard<T> {
    lock: GuardOwner<RwLock<T>>,
    value: Option<Arc<T>>,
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
        self.lock.leave(&mut self.value);
    }
}

/// Exclusive access to the value of a lock in an `Arc`, returned by
/// [`RwLock::write_owned`]. Dropping it releases the lock to the next task in
/// the queue.
#[must_use]
pub struct OwnedRwLockWriteGuard<T> {
    // Dropped before the lock, whose value can have a destructor.
    _permit: Option<OwnedPermit>,
    lock: GuardOwner<RwLock<T>>,
    value: Option<Arc<T>>,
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
        self.lock.put_back(&mut self.value);
    }
}
