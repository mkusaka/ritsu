//! Public submission races for a place. Only a poll can take it. A failed
//! attempt keeps its number; an abandoned notification goes to the next call.
use super::{retry_steps as steps, NoRoom, Room, State};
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
            if state.take(1) {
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
        let (old, next) = steps::leave(&mut state.retries, id, closed, passed);
        self.room.go_on(stopped, &state);
        drop(state);
        if let Some((id, binding)) = next {
            Call { id, binding, limit }.run();
        }
        discard(old);
    }
}

impl State {
    pub(super) fn notify(&mut self, before: usize, wake: &mut Vec<Waker>) {
        if self.retries.is_empty() || !self.waiting.is_empty() {
            return;
        }
        for (id, binding) in steps::offer(&mut self.retries, before, self.free) {
            wake.push(
                Arc::new(Call {
                    id,
                    binding,
                    limit: self.issued,
                })
                .into(),
            );
        }
    }
}

// Later owns this private waker and calls it by value, after publication.
struct Call {
    id: u64,
    binding: Binding,
    limit: u64,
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
        } = self;
        loop {
            let Binding {
                room,
                passed,
                waker,
            } = binding;
            let Err(panic) = catch_unwind(AssertUnwindSafe(|| waker.wake())) else {
                return;
            };
            discard(panic);
            if passed.swap(true, Relaxed) || id == limit {
                return;
            }
            let Some(room) = room.upgrade() else { return };
            let mut state = room.state.lock().unwrap();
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
