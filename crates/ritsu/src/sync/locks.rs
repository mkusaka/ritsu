//! A FIFO turnstile transfers exclusive ownership without keeping a
//! blocking lock across user code. Readers share immutable Arc snapshots.
use super::{OwnedPermit, Semaphore};
use std::{
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex as Cell},
};

include!("lock_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
lock_steps!(rust_items);
include!("guard_steps.rs");
guard_steps!(rust_items);
guard_access!(rust_items);
use verus_async::waiter::{claim, register};
include!("drain_steps.rs");
drain_steps!(rust_items);

use crate::primitives::{RegisteredTickets, Ticket};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

struct State<T> {
    data: Option<T>,
    queue: RegisteredTickets,
    reserved: bool,
}
pub struct Mutex<T>(Cell<State<T>>);
impl<T> Mutex<T> {
    pub fn new(value: T) -> Self {
        Self(Cell::new(State {
            data: Some(value),
            queue: RegisteredTickets::default(),
            reserved: false,
        }))
    }
    #[inline(always)]
    pub fn lock(&self) -> Lock<'_, T> {
        Lock {
            lock: self,
            ticket: None,
        }
    }
    #[inline(always)]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let mut state = self.0.lock().unwrap();
        let reserved = state.reserved;
        Some(MutexGuard {
            lock: self,
            value: Some(crate::primitives::try_lock_slot(&mut state.data, reserved)?),
        })
    }
    pub fn into_inner(self) -> T {
        take_slot(self.0.into_inner().unwrap().data)
    }
    pub fn get_mut(&mut self) -> &mut T {
        edit_slot(&mut self.0.get_mut().unwrap().data)
    }
}
impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}
#[must_use]
pub struct Lock<'a, T> {
    lock: &'a Mutex<T>,
    ticket: Option<Ticket>,
}
impl<'a, T> Future for Lock<'a, T> {
    type Output = MutexGuard<'a, T>;
    #[inline(always)]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.ticket.is_none() {
            if let Some(guard) = this.lock.try_lock() {
                return Poll::Ready(guard);
            }
        }
        this.contended(cx)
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
        let (value, old) = queue.poll_lock(data, reserved, &mut this.ticket, next);
        drop(state);
        let result = match value {
            None => Poll::Pending,
            Some(value) => Poll::Ready(MutexGuard {
                lock: this.lock,
                value: Some(value),
            }),
        };
        // A guard must already own any value if observer destruction unwinds.
        drop(old);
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
#[must_use]
pub struct MutexGuard<'a, T> {
    lock: &'a Mutex<T>,
    value: Option<T>,
}
impl<'a, T> MutexGuard<'a, T> {
    pub(super) fn source(&self) -> &'a Mutex<T> {
        self.lock
    }
}
impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        view_slot(&self.value)
    }
}
impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        edit_slot(&mut self.value)
    }
}
impl<T> Drop for MutexGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        let mut state = self.lock.0.lock().unwrap();
        restore_guard(&mut state.data, &mut self.value);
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
}

struct Shared<T> {
    value: Option<Arc<T>>,
    references: usize,
    writer: Option<Waker>,
}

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

impl<T> Future for Drain<'_, T> {
    type Output = OwnedPermit;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let next = cx.waker().clone();
        let mut data = this.lock.data.lock().unwrap();
        let (ready, old) = wait_writer(data.references, &mut data.writer, next);
        drop(data);
        drop(old);
        if ready {
            Poll::Ready(this.permit.take().unwrap())
        } else {
            Poll::Pending
        }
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
    pub async fn read(&self) -> RwLockReadGuard<'_, T> {
        if let Some(reader) = self.try_read() {
            return reader;
        }
        let _turn = self.gate.acquire().await;
        self.reader()
    }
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
    pub fn try_write(&self) -> Option<RwLockWriteGuard<'_, T>> {
        let (permit, value) = self.gate.try_acquire_if(|| self.take_exclusive())?;
        Some(RwLockWriteGuard {
            lock: self,
            value: Some(value),
            _permit: permit,
        })
    }
    pub async fn write(&self) -> RwLockWriteGuard<'_, T> {
        let mut permit = self.gate.acquire().await;
        let value = match self.take_exclusive() {
            Some(value) => value,
            None => {
                // The gate prevents new readers. The final reader either
                // already left or will take the registered writer waker.
                permit = Drain {
                    lock: self,
                    permit: Some(permit),
                }
                .await;
                self.take_exclusive().unwrap()
            }
        };
        RwLockWriteGuard {
            lock: self,
            value: Some(value),
            _permit: permit,
        }
    }
    pub fn get_mut(&mut self) -> &mut T {
        Arc::get_mut(edit_slot(&mut self.data.get_mut().unwrap().value)).unwrap()
    }
    pub fn into_inner(self) -> T {
        Arc::into_inner(take_slot(self.data.into_inner().unwrap().value)).unwrap()
    }
}
impl<T: Default> Default for RwLock<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}
#[must_use]
pub struct RwLockReadGuard<'a, T> {
    lock: &'a RwLock<T>,
    value: Option<Arc<T>>,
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
        drop(self.value.take());
        let wake = {
            let mut data = self.lock.data.lock().unwrap();
            let Shared {
                references, writer, ..
            } = &mut *data;
            finish_reader(references, writer)
        };
        if let Some(wake) = wake {
            crate::primitives::wake_selected(wake);
        }
    }
}
#[must_use]
pub struct RwLockWriteGuard<'a, T> {
    lock: &'a RwLock<T>,
    value: Option<Arc<T>>,
    _permit: OwnedPermit,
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
        restore_guard(&mut self.lock.data.lock().unwrap().value, &mut self.value);
    }
}
