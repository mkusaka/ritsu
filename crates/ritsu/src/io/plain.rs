//! How a driver owner sleeps while its queue can only hold interrupts. The
//! Loom model compiles this file with its own primitives. See docs/driver.md.
use super::{AtomicBool, Condvar, Mutex, Ordering, Token};

/// A condition variable beside the queue. It is cheaper to wait on and to
/// signal, but no event ends the wait.
pub(super) struct Plain {
    // Whether the owner sleeps here. It writes this before each sleep and
    // publishes it with `Token::prepare`. A waker that saw the token parked
    // reads this value, or a later one if that sleep is already over.
    chosen: AtomicBool,
    lock: Mutex<()>,
    woken: Condvar,
}

impl Plain {
    pub(super) fn new() -> Self {
        Self {
            chosen: AtomicBool::new(false),
            lock: Mutex::new(()),
            woken: Condvar::new(),
        }
    }

    /// Owner only, before `Token::prepare`.
    pub(super) fn choose(&self, here: bool) {
        self.chosen.store(here, Ordering::Relaxed);
    }

    /// Owner only, after `Token::prepare` returned true. Returns once the
    /// token is notified.
    pub(super) fn sleep(&self, token: &Token) {
        let mut held = self.lock.lock().unwrap();
        while token.parked() {
            held = self.woken.wait(held).unwrap();
        }
    }

    /// Call after `Token::notify` returned true. Returns false if the owner
    /// chose its queue, which then needs an interrupt.
    pub(super) fn wake(&self) -> bool {
        if !self.chosen.load(Ordering::Relaxed) {
            return false;
        }
        // The owner holds the lock from its look at the token to the wait.
        drop(self.lock.lock().unwrap());
        self.woken.notify_one();
        true
    }

    /// The last choice.
    #[cfg(test)]
    pub(super) fn chosen(&self) -> bool {
        self.chosen.load(Ordering::Relaxed)
    }
}
