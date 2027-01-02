//! Guards and permits that outlive the call that returned them.
use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::Mutex,
    task::{Poll, Waker},
};

/// Keeps what one operation acquired until another one releases it.
///
/// An acquisition is visible to others before its caller has the guard in hand.
/// So a release waits here for the guard. The specification does the same: a
/// release waits while nothing is held.
///
/// A model does not see its lock, like the rest of the bookkeeping.
pub struct Held<T>(Mutex<Shelf<T>>);

struct Shelf<T> {
    items: VecDeque<T>,
    waiting: Vec<Waker>,
}

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self(Mutex::new(Shelf {
            items: VecDeque::new(),
            waiting: Vec::new(),
        }))
    }
}

impl<T> Held<T> {
    /// Keep a guard.
    pub fn put(&self, item: T) {
        let waiting = {
            let mut shelf = self.0.lock().unwrap();
            shelf.items.push_back(item);
            std::mem::take(&mut shelf.waiting)
        };
        waiting.into_iter().for_each(Waker::wake);
    }

    /// Wait for a guard and take it. Drop it afterwards to release.
    pub async fn take(&self) -> T {
        poll_fn(|cx| self.poll_take(|| cx.waker().clone())).await
    }

    fn poll_take(&self, make_waker: impl FnOnce() -> Waker) -> Poll<T> {
        // Cloning can call user code; also drop an unused clone after unlocking.
        let waiter = make_waker();
        let mut shelf = self.0.lock().unwrap();
        if let Some(item) = shelf.items.pop_front() {
            return Poll::Ready(item);
        }
        shelf.waiting.push(waiter);
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_the_observer_without_the_shelf_lock() {
        let held = Held::<u8>::default();
        assert!(held
            .poll_take(|| {
                assert!(
                    held.0.try_lock().is_ok(),
                    "observer prepared under the shelf lock"
                );
                Waker::noop().clone()
            })
            .is_pending());
        held.put(42);
        assert_eq!(held.poll_take(|| Waker::noop().clone()), Poll::Ready(42));
    }
}
