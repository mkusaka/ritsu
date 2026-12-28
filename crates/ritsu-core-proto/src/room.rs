//! Units that several callers share, with a line for those that wait. A scope has one for its
//! tasks, one for its bytes and one for its blocking jobs.
//!
//! - **First come, first served.** Nobody passes a call that waits, also if a smaller one behind
//!   it would fit. So a large call is served once enough units come back.
//! - The units are given to a waiting call when they come back and not when it is polled again.
//!   A call that is dropped after that passes them on. **One that is only kept, neither polled nor
//!   dropped, holds them**, and others wait for those units.
//! - No code of a user runs under the lock.
use crate::{base::budget, sys::sync::Mutex};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{ready, Context, Poll, Waker},
};

/// Why a call for units ended without them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoom {
    /// The scope was closed.
    Closed,
    /// The call asks for more than there can ever be.
    TooLarge,
    /// The time of the scope is over.
    Late,
}

impl fmt::Display for NoRoom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "the scope is closed",
            Self::TooLarge => "more than the limit of the scope",
            Self::Late => "the time of the scope is over",
        })
    }
}

impl std::error::Error for NoRoom {}

struct State {
    free: usize,
    closed: bool,
    /// The number of the next call that waits.
    next: u64,
    waiting: BTreeMap<u64, (usize, Waker)>,
    /// Calls that have their units and were not polled since.
    served: BTreeSet<u64>,
}

impl State {
    fn take(&mut self, units: usize) -> bool {
        let fits = !self.closed && self.waiting.is_empty() && units <= self.free;
        if fits {
            self.free -= units;
        }
        fits
    }

    /// Serve the calls at the front that fit. The caller wakes them after the lock.
    fn serve(&mut self) -> Vec<Waker> {
        let mut wake = Vec::new();
        while let Some(first) = self.waiting.first_entry() {
            let units = first.get().0;
            if units > self.free {
                break;
            }
            self.free -= units;
            let (number, (_, waker)) = first.remove_entry();
            self.served.insert(number);
            wake.push(waker);
        }
        wake
    }
}

/// See the module.
pub struct Room {
    most: usize,
    state: Mutex<State>,
}

impl Room {
    /// Room for this many units.
    pub fn new(most: usize) -> Self {
        Self {
            most,
            state: Mutex::new(State {
                free: most,
                closed: false,
                next: 0,
                waiting: BTreeMap::new(),
                served: BTreeSet::new(),
            }),
        }
    }

    /// Units that somebody has.
    pub fn used(&self) -> usize {
        self.most - self.state.lock().unwrap().free
    }

    /// Take units without waiting. This also fails after the close, and while a call waits whose
    /// units are not there yet.
    pub fn try_take(&self, units: usize) -> bool {
        self.state.lock().unwrap().take(units)
    }

    /// Wait for units.
    pub fn take(self: &Arc<Self>, units: usize) -> Take {
        Take {
            room: self.clone(),
            units,
            place: None,
        }
    }

    /// Give units back that were taken before.
    pub fn give_back(&self, units: usize) {
        let mut state = self.state.lock().unwrap();
        state.free += units;
        let wake = state.serve();
        drop(state);
        wake.into_iter().for_each(crate::task::call);
    }

    /// Give out nothing any more. Calls that wait end with an error. Units that were given out
    /// stay valid.
    pub fn close(&self) {
        let waiting = self.shut();
        waiting
            .into_values()
            .for_each(|(_, waker)| crate::task::call(waker));
    }

    /// As [`Self::close`], but the caller has to wake these.
    pub(crate) fn shut(&self) -> BTreeMap<u64, (usize, Waker)> {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        std::mem::take(&mut state.waiting)
    }
}

/// Waits for units. It joins the line with its first poll. Dropping it leaves the line, and
/// units that it was given go to the next one.
#[must_use = "it waits only when it is polled"]
pub struct Take {
    room: Arc<Room>,
    units: usize,
    /// Its number while it is in the line or served.
    place: Option<u64>,
}

impl Future for Take {
    type Output = Result<(), NoRoom>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        if this.units > this.room.most {
            return Poll::Ready(Err(NoRoom::TooLarge));
        }
        if this.place.is_none() {
            // Before it takes anything. A call that waits is served by others and never yields.
            ready!(budget::poll_available(context));
            if this.room.try_take(this.units) {
                budget::spend();
                return Poll::Ready(Ok(()));
            }
        }
        // Code of a user, so before the lock. The old one is dropped after it.
        let waker = context.waker().clone();
        let mut state = this.room.state.lock().unwrap();
        let old = match this.place {
            None if state.closed => return Poll::Ready(Err(NoRoom::Closed)),
            None => {
                if state.take(this.units) {
                    budget::spend();
                    return Poll::Ready(Ok(()));
                }
                let number = state.next;
                state.next += 1;
                state.waiting.insert(number, (this.units, waker));
                this.place = Some(number);
                None
            }
            Some(number) => {
                if state.served.remove(&number) {
                    this.place = None;
                    budget::spend();
                    return Poll::Ready(Ok(()));
                }
                let Some(waiting) = state.waiting.get_mut(&number) else {
                    this.place = None;
                    return Poll::Ready(Err(NoRoom::Closed));
                };
                Some(std::mem::replace(&mut waiting.1, waker))
            }
        };
        drop(state);
        crate::task::discard(old);
        Poll::Pending
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        let Some(number) = self.place else { return };
        let mut state = self.room.state.lock().unwrap();
        if state.served.remove(&number) {
            state.free += self.units;
        }
        let old = state.waiting.remove(&number);
        // Those behind it may fit now.
        let wake = state.serve();
        drop(state);
        crate::task::discard(old);
        wake.into_iter().for_each(crate::task::call);
    }
}
