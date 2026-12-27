//! A timed wait in a queue of the kernel beside a condition variable. The
//! protocol is production code. The queue is modeled. It keeps a trigger until
//! the waiter takes it. Its waits never expire here, so a lost trigger is a
//! deadlock.
#![forbid(unsafe_code)]
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread,
};
use std::{
    sync::{LockResult, OnceLock},
    time::Duration,
};
#[path = "../../src/timed/condvar.rs"]
mod condvar;
use condvar::TimedCondvar;

#[derive(Default)]
struct Alert {
    triggered: Mutex<bool>,
    changed: Condvar,
}
impl Alert {
    fn new() -> Option<Self> {
        Some(Self::default())
    }
    fn wait(&self, _: Duration) {
        let mut triggered = self.triggered.lock().unwrap();
        while !std::mem::take(&mut *triggered) {
            triggered = self.changed.wait(triggered).unwrap();
        }
    }
    fn trigger(&self) {
        *self.triggered.lock().unwrap() = true;
        self.changed.notify_one();
    }
}

#[derive(Default)]
struct Shared {
    count: Mutex<usize>,
    changed: TimedCondvar,
}
impl Shared {
    fn add(&self, locked: bool) {
        let mut count = self.count.lock().unwrap();
        *count += 1;
        if locked {
            self.changed.notify_one();
        } else {
            drop(count);
            self.changed.notify_one();
        }
    }
    /// Wait for this count, with or without a limit.
    fn reach(&self, count: usize, timed: bool) {
        let mut held = self.count.lock().unwrap();
        while *held < count {
            held = if timed {
                let limit = Duration::from_secs(1);
                self.changed.wait_timeout(&self.count, held, limit)
            } else {
                self.changed.wait(held).unwrap()
            };
        }
    }
}

fn race(locked: bool, waits: [bool; 2]) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(3);
    model.check(move || {
        let shared = Arc::new(Shared::default());
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let shared = shared.clone();
                thread::spawn(move || shared.add(locked))
            })
            .collect();
        // The second notifier can still act on the kind of the first wait.
        shared.reach(1, waits[0]);
        shared.reach(2, waits[1]);
        for thread in threads {
            thread.join().unwrap();
        }
    });
}

#[test]
fn no_notification_is_lost_between_waits_of_either_kind() {
    for locked in [false, true] {
        for first in [false, true] {
            for second in [false, true] {
                race(locked, [first, second]);
            }
        }
    }
}
