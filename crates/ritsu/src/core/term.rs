//! The time of a scope. The members are its tasks. The end is announced once, by the timer.
//!
//! - **Nobody is missed.** The end and each entry take the same lock, and a member enters before
//!   anybody else can run it. So the end comes first and refuses it, or it is in the list, from
//!   which nobody but itself takes it.
//! - The members are stopped in portions, because there can be any number of them.
//! - Members that the end stopped stay in the list until they are gone. So what is left there
//!   after the end does not let itself be stopped, and can be named.
use crate::moving_core::{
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

#[path = "term/steps.rs"]
mod steps;
pub(crate) use steps::advance;
use steps::State;

/// See the module.
pub struct Term<T> {
    /// Written under the lock.
    over: AtomicBool,
    state: Mutex<State<T, Waker>>,
}

impl<T> Default for Term<T> {
    fn default() -> Self {
        Self {
            over: AtomicBool::new(false),
            state: Mutex::new(State::new()),
        }
    }
}

impl<T: Clone> Term<T> {
    /// Add a member. After the end it comes back.
    pub fn enter(&self, number: usize, member: T) -> Result<(), T> {
        let mut state = self.state.lock().unwrap();
        let before = state.enter(self.is_over(), number, member)?;
        drop(state);
        debug_assert!(before.is_none(), "one number for two members");
        Ok(())
    }

    /// A member is gone. Drop the result where that is allowed.
    pub fn leave(&self, number: usize) -> Option<T> {
        self.state.lock().unwrap().leave(number)
    }

    /// The time is over. From here on nobody enters. The caller has to wake these.
    pub fn end(&self) -> BTreeMap<u64, Waker> {
        let mut state = self.state.lock().unwrap();
        self.over.store(true, SeqCst);
        state.detach()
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
        let registered = state.register(this.term.over.load(SeqCst), &mut this.place, waker);
        drop(state);
        let Ok(old) = registered else {
            return Poll::Ready(());
        };
        discard(old);
        Poll::Pending
    }
}

impl<T> Drop for Over<T> {
    fn drop(&mut self) {
        if let Some(place) = self.place {
            let old = self.term.state.lock().unwrap().withdraw(place);
            discard(old);
        }
    }
}

#[cfg(all(test, not(ritsu_core_model)))]
mod tests {
    use super::*;
    use std::{sync::atomic::AtomicUsize, task::Wake};

    #[test]
    fn replacement_and_withdrawal_release_the_waker_outside_the_lock() {
        struct Check(Arc<Term<()>>, Arc<AtomicUsize>);
        impl Wake for Check {
            fn wake(self: Arc<Self>) {
                panic!("neither replacement nor withdrawal should wake a waiter");
            }
        }
        impl Drop for Check {
            fn drop(&mut self) {
                if self.0.state.try_lock().is_ok() {
                    self.1.fetch_add(1, SeqCst);
                }
            }
        }
        let term = Arc::new(Term::default());
        let released = Arc::new(AtomicUsize::new(0));
        let mut wait = term.over();
        for _ in 0..2 {
            let waker = Waker::from(Arc::new(Check(term.clone(), released.clone())));
            assert!(Pin::new(&mut wait)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        assert_eq!(released.load(SeqCst), 1);
        drop(wait);
        assert_eq!(released.load(SeqCst), 2);
        assert!(term.end().is_empty());
    }
}
