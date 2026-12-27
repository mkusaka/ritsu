//! Condition variables whose timed waits end on time.
//!
//! On macOS a timed wait of the standard library can end 160 ms late, whatever
//! its length, while the timeout of kevent is a few milliseconds late at most.
//! See docs/driver.md. Elsewhere this is a plain condition variable.
use crate::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LockResult, Mutex, MutexGuard, OnceLock};

#[path = "timed/condvar.rs"]
mod condvar;
pub(crate) use condvar::TimedCondvar;

#[cfg(target_os = "macos")]
use crate::io::Alert;

/// No target but macOS needs one.
#[cfg(not(target_os = "macos"))]
enum Alert {}
#[cfg(not(target_os = "macos"))]
impl Alert {
    fn new() -> Option<Self> {
        None
    }
    fn wait(&self, _: std::time::Duration) {
        match *self {}
    }
    fn trigger(&self) {
        match *self {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn a_notification_ends_waits_of_both_kinds_and_a_limit_ends_a_timed_one() {
        const ROUNDS: usize = 2000;
        let shared = Arc::new((Mutex::new(0), TimedCondvar::default()));
        let peer = shared.clone();
        // Each side waits for the other one. A lost wake takes a minute.
        let start = Instant::now();
        let limit = Duration::from_secs(60);
        let thread = thread::spawn(move || {
            for round in 0..ROUNDS {
                while *peer.0.lock().unwrap() != 2 * round + 1 {
                    thread::yield_now();
                }
                *peer.0.lock().unwrap() += 1;
                peer.1.notify_one();
            }
        });
        let (count, changed) = &*shared;
        for round in 0..ROUNDS {
            let mut held = count.lock().unwrap();
            *held += 1;
            while *held != 2 * round + 2 {
                held = if round % 3 == 0 {
                    changed.wait(held).unwrap()
                } else {
                    changed.wait_timeout(count, held, limit)
                };
            }
        }
        thread.join().unwrap();
        assert!(start.elapsed() < limit, "a wake was lost");
        let (wait, start) = (Duration::from_millis(20), Instant::now());
        let mut held = count.lock().unwrap();
        while start.elapsed() < wait {
            held = changed.wait_timeout(count, held, wait.saturating_sub(start.elapsed()));
        }
    }
}
