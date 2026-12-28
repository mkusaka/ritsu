//! The time of a scope. The members are its tasks. The end is announced once, by the timer.
//!
//! - **Nobody is missed.** The end and each entry take the same lock, and a member enters before
//!   anybody else can run it. So the end comes first and refuses it, or it is in the list, from
//!   which nobody but itself takes it.
//! - The members are stopped in portions, because there can be any number of them.
//! - Members that the end stopped stay in the list until they are gone. So what is left there
//!   after the end does not let itself be stopped, and can be named.
use crate::{
    sys::sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Mutex,
    },
    task::discard,
};
use std::{
    collections::BTreeMap,
    future::Future,
    ops::Bound::{Excluded, Unbounded},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

struct State<T> {
    /// By a number that is different for all that are there.
    members: BTreeMap<usize, T>,
    next: u64,
    waiting: BTreeMap<u64, Waker>,
}

/// See the module.
pub struct Term<T> {
    /// Written under the lock.
    over: AtomicBool,
    state: Mutex<State<T>>,
}

impl<T> Default for Term<T> {
    fn default() -> Self {
        let state = State {
            members: BTreeMap::new(),
            next: 0,
            waiting: BTreeMap::new(),
        };
        Self {
            over: AtomicBool::new(false),
            state: Mutex::new(state),
        }
    }
}

impl<T: Clone> Term<T> {
    /// Add a member. After the end it comes back.
    pub fn enter(&self, number: usize, member: T) -> Result<(), T> {
        let mut state = self.state.lock().unwrap();
        if self.is_over() {
            return Err(member);
        }
        let before = state.members.insert(number, member);
        drop(state);
        debug_assert!(before.is_none(), "one number for two members");
        Ok(())
    }

    /// A member is gone. Drop the result where that is allowed.
    pub fn leave(&self, number: usize) -> Option<T> {
        self.state.lock().unwrap().members.remove(&number)
    }

    /// The time is over. From here on nobody enters. The caller has to wake these.
    pub fn end(&self) -> BTreeMap<u64, Waker> {
        let mut state = self.state.lock().unwrap();
        self.over.store(true, SeqCst);
        std::mem::take(&mut state.waiting)
    }

    /// The next members to stop after the end, in the order of their numbers, behind `last`.
    pub fn portion(&self, last: Option<usize>, most: usize) -> Vec<(usize, T)> {
        let state = self.state.lock().unwrap();
        let behind = last.map_or(Unbounded, Excluded);
        let members = state.members.range((behind, Unbounded)).take(most);
        members
            .map(|(number, member)| (*number, member.clone()))
            .collect()
    }

    /// Whether the time is over. One atomic load, so that it cannot wait or fail.
    pub fn is_over(&self) -> bool {
        self.over.load(SeqCst)
    }

    /// The members that are still there after the end. Empty before it.
    pub fn overdue(&self) -> Vec<T> {
        let state = self.state.lock().unwrap();
        if !self.is_over() {
            return Vec::new();
        }
        state.members.values().cloned().collect()
    }

    /// Wait for the end.
    pub fn over(self: &Arc<Self>) -> Over<T> {
        Over {
            term: self.clone(),
            place: None,
        }
    }
}

/// Waits for the end of a [`Term`].
#[must_use = "it waits only when it is polled"]
pub struct Over<T> {
    term: Arc<Term<T>>,
    place: Option<u64>,
}

impl<T> Future for Over<T> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let this = &mut *self;
        // Code of a user, so before the lock. The old one is dropped after it.
        let waker = context.waker().clone();
        let mut state = this.term.state.lock().unwrap();
        if this.term.over.load(SeqCst) {
            return Poll::Ready(());
        }
        let place = *this.place.get_or_insert_with(|| {
            state.next += 1;
            state.next
        });
        let old = state.waiting.insert(place, waker);
        drop(state);
        discard(old);
        Poll::Pending
    }
}

impl<T> Drop for Over<T> {
    fn drop(&mut self) {
        if let Some(place) = self.place {
            let old = self.term.state.lock().unwrap().waiting.remove(&place);
            discard(old);
        }
    }
}
