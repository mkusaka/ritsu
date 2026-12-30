//! Public submission races for a place. Only a poll can take it. A failed
//! attempt keeps its number; an abandoned notification goes to the next call.
use super::{line, retry_steps as steps, NoRoom, Room, State};
use crate::{sys::sync::atomic::AtomicBool, task::discard};
use std::{
    future::poll_fn,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{atomic::Ordering::Relaxed, Arc, Weak},
    task::{Poll, Wake, Waker},
};

pub(super) struct Binding {
    pub(super) waker: Waker,
    room: Weak<Room>,
    // Cancellation and callback failure can race, even within wake itself.
    passed: Arc<AtomicBool>,
}

struct Ticket<'a> {
    room: &'a Arc<Room>,
    number: Option<u64>,
    passed: Arc<AtomicBool>,
}

impl Room {
    pub(crate) async fn retry(self: &Arc<Self>) -> Result<(), NoRoom> {
        let mut ticket = Ticket {
            room: self,
            number: None,
            passed: Arc::default(),
        };
        poll_fn(|cx| ticket.poll(cx.waker().clone())).await
    }

    #[cfg(ritsu_model)]
    pub async fn model_retry(self: &Arc<Self>) -> Result<(), NoRoom> {
        self.retry().await
    }

    #[cfg(ritsu_model)]
    pub fn model_expiry(self: &Arc<Self>) -> Waker {
        let state = self.state.lock().unwrap();
        let (&id, passed) = state.offers.first_key_value().unwrap();
        Arc::new(Expire {
            id,
            room: Arc::downgrade(self),
            passed: passed.clone(),
        })
        .into()
    }
}

impl Ticket<'_> {
    fn poll(&mut self, waker: Waker) -> Poll<Result<(), NoRoom>> {
        let room = self.room;
        let mut state = room.state.lock().unwrap();
        if state.closed || (self.number.is_none() && state.issued == u64::MAX) {
            drop(state);
            discard(waker);
            return Poll::Ready(Err(NoRoom::Closed));
        }
        if let Some(stock) = room.stock.as_ref().filter(|_| !room.is_stopped(&state)) {
            state.free += stock.stop();
        }
        if !self
            .number
            .is_some_and(|id| state.retries.contains_key(&id))
        {
            if state.compete(self.number) {
                self.number = None;
                self.passed.store(true, Relaxed);
                room.go_on(true, &state);
                drop(state);
                discard(waker);
                return Poll::Ready(Ok(()));
            }
            if self.number.is_some() {
                // An earlier callback may still be unwinding. Give this binding its own handoff.
                self.passed = Arc::default();
            }
            #[cfg(feature = "counters")]
            {
                state.waits = state.waits.wrapping_add(1);
            }
        }
        let binding = Binding {
            waker,
            room: Arc::downgrade(room),
            passed: self.passed.clone(),
        };
        let State {
            retries, issued, ..
        } = &mut *state;
        let old = steps::bind(retries, issued, &mut self.number, binding);
        drop(state);
        if let Some(old) = old {
            // Replacing a waker can release a seat or close admission. If this
            // binding was selected in between, Drop forwards even on success.
            discard(old);
            if room.try_take(1) {
                return Poll::Ready(Ok(()));
            }
            if room.state.lock().unwrap().closed {
                return Poll::Ready(Err(NoRoom::Closed));
            }
        }
        Poll::Pending
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let Some(id) = self.number else { return };
        let mut state = self.room.state.lock().unwrap();
        let stopped = self.room.is_stopped(&state);
        let closed = state.closed;
        let limit = state.issued;
        let passed = self.passed.swap(true, Relaxed);
        let grant = !passed && state.offers.contains_key(&id);
        let (old, next) = steps::leave(&mut state.retries, id, closed, passed || grant);
        let mut wake = if grant {
            state.pass_offer(id)
        } else {
            Vec::new()
        };
        self.room.go_on(stopped, &state);
        drop(state);
        crate::task::deliver(&mut wake);
        if let Some((id, binding)) = next {
            Call {
                id,
                binding,
                limit,
                mixed: false,
            }
            .run();
        }
        discard(old);
    }
}

impl State {
    pub(super) fn compete(&mut self, number: Option<u64>) -> bool {
        if self.offers.is_empty() {
            return self.take(1);
        }
        if number.and_then(|id| self.offers.remove(&id)).is_none() {
            // The competitor spent the seat. Neither a late failure nor a
            // cancellation should forward that same offer to another waiter.
            let (_, passed) = self.offers.pop_first().unwrap();
            passed.store(true, Relaxed);
        }
        self.free -= 1;
        true
    }

    pub(super) fn release(&mut self, mut units: usize) -> Vec<Waker> {
        steps::credit(&mut self.free, units);
        if self.retries.is_empty() && self.offers.is_empty() {
            return line::serve(&mut self.waiting, &mut self.served, &mut self.free);
        }
        let mut wake = Vec::new();
        let limit = self.issued;
        let call = |id, binding, mixed| {
            Arc::new(Call {
                id,
                binding,
                limit,
                mixed,
            })
            .into()
        };
        while units > 0 && !self.waiting.is_empty() && !self.retries.is_empty() {
            match steps::contest(
                &mut self.waiting,
                &mut self.retries,
                &mut self.served,
                &mut self.free,
                &mut self.retry_next,
            ) {
                steps::Choice::Grant(waker) => wake.push(waker),
                steps::Choice::Retry(id, binding) => {
                    self.offers.insert(id, binding.passed.clone());
                    wake.push(call(id, binding, true));
                }
            }
            units -= 1;
        }
        // Only the unoffered balance can fund grants. A cancellation or an
        // empty stock settlement must not reissue an outstanding offer.
        if !self.waiting.is_empty() && units > 0 {
            let mut available = self.free - self.offers.len();
            wake.extend(line::serve(
                &mut self.waiting,
                &mut self.served,
                &mut available,
            ));
            self.free = available + self.offers.len();
        }
        if self.waiting.is_empty() {
            self.offers.clear();
            if !self.retries.is_empty() {
                for (id, binding) in steps::offer(&mut self.retries, self.free - units, self.free) {
                    wake.push(call(id, binding, false));
                }
            }
        }
        wake
    }

    fn offered(&self, id: u64, passed: &Arc<AtomicBool>) -> bool {
        // A lost attempt can already have a new offer under the same number.
        self.offers.get(&id).is_some_and(|p| Arc::ptr_eq(p, passed))
    }

    fn pass_offer(&mut self, id: u64) -> Vec<Waker> {
        self.offers.remove(&id);
        let mut available = 1;
        let wake = line::serve(&mut self.waiting, &mut self.served, &mut available);
        debug_assert_eq!(available, 0);
        self.free -= 1;
        if self.waiting.is_empty() {
            self.offers.clear();
        }
        wake
    }
}

// Later owns this private waker and calls it by value, after publication.
struct Call {
    id: u64,
    binding: Binding,
    limit: u64,
    mixed: bool,
}
impl Wake for Call {
    fn wake(self: Arc<Self>) {
        if let Some(call) = Arc::into_inner(self) {
            call.run();
        }
    }
}
impl Call {
    fn run(self) {
        let Self {
            mut id,
            mut binding,
            limit,
            mut mixed,
        } = self;
        loop {
            let Binding {
                room,
                passed,
                waker,
            } = binding;
            let Err(panic) = catch_unwind(AssertUnwindSafe(|| waker.wake())) else {
                #[cfg(not(ritsu_model))]
                if mixed && !passed.load(Relaxed) {
                    Expire { id, room, passed }.arm();
                }
                return;
            };
            discard(panic);
            if passed.swap(true, Relaxed) || (!mixed && id == limit) {
                return;
            }
            let Some(room) = room.upgrade() else { return };
            let mut state = room.state.lock().unwrap();
            if mixed && state.offered(id, &passed) {
                let mut wake = state.pass_offer(id);
                room.go_on(true, &state);
                drop(state);
                crate::task::deliver(&mut wake);
                return;
            }
            if id == limit {
                return;
            }
            mixed = false;
            // Only later tickets from the original cohort, with their latest wakers.
            let line = &mut state.retries;
            let key = line.range(id + 1..).next().map(|(&key, _)| key);
            let Some(next) = steps::successor(line, id, limit, key) else {
                return;
            };
            (id, binding) = next;
            room.go_on(true, &state);
        }
    }
}

// No later return need exist. Give an unpolled mixed notification a
// deadline, without retaining the room or running a timer for retries alone.
struct Expire {
    id: u64,
    room: Weak<Room>,
    passed: Arc<AtomicBool>,
}

#[cfg(not(ritsu_model))]
impl Expire {
    fn arm(self) {
        let wake = Waker::from(Arc::new(self));
        if let Ok(driver) = crate::executor::fallback() {
            let due = crate::sys::time::now() + std::time::Duration::from_millis(10);
            driver.alarm(None, due, wake);
        } else {
            wake.wake();
        }
    }
}

impl Wake for Expire {
    fn wake(self: Arc<Self>) {
        let Some(room) = self.room.upgrade() else {
            return;
        };
        let mut state = room.state.lock().unwrap();
        if !state.offered(self.id, &self.passed) || self.passed.swap(true, Relaxed) {
            return;
        }
        let mut wake = state.pass_offer(self.id);
        room.go_on(true, &state);
        drop(state);
        crate::task::deliver(&mut wake);
    }
}
