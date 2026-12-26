//! A FIFO turnstile transfers exclusive ownership without keeping a
//! blocking lock across user code. Readers share immutable Arc snapshots.
use super::{Event, OwnedPermit, Semaphore};
use std::{
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex as Cell},
};

include!("lock_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
lock_steps!(rust_items);
use verus_async::waiter::{claim, register};
include!("drain_steps.rs");
drain_steps!(rust_items);

use crate::primitives::{Ticket, Tickets};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

struct State<T> {
    data: Option<T>,
    queue: Tickets,
    reserved: bool,
}
impl<T> State<T> {
    #[inline(always)]
    fn select(&mut self) -> Option<Waker> {
        if self.queue.is_empty() {
            self.reserved = false;
            return None;
        }
        let next = self.queue.select();
        self.reserved = next.is_some();
        next.and_then(|(_, w)| w)
    }
}

pub struct Mutex<T>(Cell<State<T>>);
impl<T> Mutex<T> {
    pub fn new(value: T) -> Self {
        Self(Cell::new(State {
            data: Some(value),
            queue: Tickets::default(),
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
        if state.reserved {
            return None;
        }
        Some(MutexGuard {
            lock: self,
            value: Some(withdraw(&mut state.data)?),
        })
    }
    pub fn into_inner(self) -> T {
        self.0.into_inner().unwrap().data.unwrap()
    }
    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut().unwrap().data.as_mut().unwrap()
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
        let mut next = cx.waker().clone();
        let mut state = this.lock.0.lock().unwrap();
        if let Some(id) = this.ticket {
            match state.queue.update(id, next) {
                Ok(old) => {
                    drop(state);
                    drop(old);
                    return Poll::Pending;
                }
                Err(unused) => next = unused.unwrap(),
            }
            // A selected ticket is absent. No newcomer may steal its grant.
            state.reserved = false;
            this.ticket = None;
        } else if state.reserved || state.data.is_none() {
            state.queue.subscribe(&mut this.ticket, next);
            return Poll::Pending;
        }
        let value = withdraw(&mut state.data).unwrap();
        drop(state);
        let guard = MutexGuard {
            lock: this.lock,
            value: Some(value),
        };
        drop(next);
        Poll::Ready(guard)
    }
}
impl<T> Drop for Lock<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.ticket.is_some() {
            let mut state = self.lock.0.lock().unwrap();
            let (removed, transfer) = state.queue.abandon(&mut self.ticket);
            let wake = if transfer { state.select() } else { None };
            drop(state);
            drop(removed);
            if let Some(waker) = wake {
                waker.wake();
            }
        }
    }
}
#[must_use]
pub struct MutexGuard<'a, T> {
    lock: &'a Mutex<T>,
    value: Option<T>,
}
impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value.as_ref().unwrap()
    }
}
impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value.as_mut().unwrap()
    }
}
impl<T> Drop for MutexGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        let mut state = self.lock.0.lock().unwrap();
        restore(&mut state.data, self.value.take().unwrap());
        if state.queue.is_empty() {
            return;
        }
        let wake = state.select();
        drop(state);
        if let Some(waker) = wake {
            waker.wake();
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
            drop(old);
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
        self.reader(self.gate.acquire().await)
    }
    pub fn try_read(&self) -> Option<RwLockReadGuard<'_, T>> {
        Some(self.reader(self.gate.try_acquire()?))
    }
    fn reader(&self, _turn: OwnedPermit) -> RwLockReadGuard<'_, T> {
        let mut state = self.data.lock().unwrap();
        let shared = state.value.as_ref().unwrap().clone();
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
        let permit = self.gate.try_acquire()?;
        let value = self.take_exclusive()?;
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
        Arc::get_mut(self.data.get_mut().unwrap().value.as_mut().unwrap()).unwrap()
    }
    pub fn into_inner(self) -> T {
        Arc::into_inner(self.data.into_inner().unwrap().value.unwrap()).unwrap()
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
        self.value.as_ref().unwrap()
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
            wake.wake();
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
        self.value.as_ref().unwrap()
    }
}
impl<T> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::get_mut(self.value.as_mut().unwrap()).unwrap()
    }
}
impl<T> Drop for RwLockWriteGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        restore(
            &mut self.lock.data.lock().unwrap().value,
            self.value.take().unwrap(),
        );
    }
}

struct Round {
    arrived: usize,
    generation: u128,
}
/// Reusable barrier. Cancelling a wait before its round completes
/// withdraws one arrival. Exactly one completing participant is leader.
pub struct Barrier {
    target: usize,
    state: Cell<Round>,
    completed: Event,
}
#[derive(Debug)]
pub struct BarrierWaitResult(bool);
impl BarrierWaitResult {
    pub fn is_leader(&self) -> bool {
        self.0
    }
}
struct Arrival<'a>(&'a Barrier, u128);
impl Drop for Arrival<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        if state.generation == self.1 {
            state.arrived -= 1;
        }
    }
}
impl Barrier {
    pub fn new(target: usize) -> Self {
        Self {
            target: target.max(1),
            state: Cell::new(Round {
                arrived: 0,
                generation: 0,
            }),
            completed: Event::new(),
        }
    }
    pub async fn wait(&self) -> BarrierWaitResult {
        let arrival = {
            let mut state = self.state.lock().unwrap();
            state.arrived += 1;
            if state.arrived == self.target {
                state.generation = state
                    .generation
                    .checked_add(1)
                    .expect("barrier generations exhausted");
                state.arrived = 0;
                None
            } else {
                Some(Arrival(self, state.generation))
            }
        };
        let Some(arrival) = arrival else {
            self.completed.notify_all();
            return BarrierWaitResult(true);
        };
        loop {
            let wait = self.completed.listen();
            if self.state.lock().unwrap().generation != arrival.1 {
                return BarrierWaitResult(false);
            }
            wait.await;
        }
    }
}
