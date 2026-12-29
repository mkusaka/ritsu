//! One all-asleep sample. The Loom runtime queue ignores deadlines, so record
//! requests that survive wait entry, not elapsed time or kernel delivery.
#![cfg(not(miri))]
#![allow(dead_code)]
use loom::{
    sync::{atomic::Ordering::SeqCst, Arc, Condvar, Mutex},
    thread,
};
use std::time::{Duration, Instant};

#[path = "../src/sleep.rs"]
mod duty;
#[path = "../src/marks.rs"]
mod marks;
#[path = "../src/driver/lookout/rest.rs"]
mod rest;
#[cfg(feature = "counters")]
mod metrics {
    pub fn add(_: usize, _: u64) {}
}
mod sys {
    pub mod time {
        pub use std::time::Instant;
        pub fn now() -> Instant {
            Instant::now()
        }
    }
    pub mod sync {
        pub mod atomic {
            pub use loom::sync::atomic::Ordering;
            // Loom models SC loads as acquire. Use an identity RMW to see
            // the current mask, not an older value forbidden by SC.
            #[derive(Default)]
            pub struct AtomicU64(loom::sync::atomic::AtomicU64);
            impl AtomicU64 {
                pub fn load(&self, order: Ordering) -> u64 {
                    assert_eq!(order, Ordering::SeqCst);
                    self.0.fetch_or(0, order)
                }
            }
            impl std::ops::Deref for AtomicU64 {
                type Target = loom::sync::atomic::AtomicU64;
                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    movable: bool,
    requests: Mutex<usize>,
}
impl Queue {
    fn set_alarm(&self, due: impl FnOnce() -> Option<Instant>) -> bool {
        if self.movable {
            assert!(due().is_some());
            *self.requests.lock().unwrap() += 1;
        }
        self.movable
    }
    fn notify(&self) {
        *self.requests.lock().unwrap() += 1;
    }
}

#[derive(Default)]
struct Lookout {
    interval: Duration,
    resting: loom::sync::atomic::AtomicBool,
    calls: Mutex<()>,
    ready: Condvar,
    outer: Queue,
}
impl Lookout {
    fn requests(&self) -> usize {
        *self.outer.requests.lock().unwrap()
    }
}

#[test]
fn two_departures_are_covered_before_either_callback() {
    for movable in [true, false] {
        loom::model(move || {
            let mut r = Lookout::default();
            r.outer.movable = movable;
            let r = Arc::new(r);
            assert!(r.rest(|| true));
            // Both workers have left their bits. Either can reach awake first.
            let other = r.clone();
            let worker = thread::spawn(move || {
                other.awake();
                other.requests()
            });
            r.awake();
            let here = r.requests();
            let there = worker.join().unwrap();
            assert_eq!((here, there), (1, 1), "uncovered callback");
            assert_eq!(r.requests(), 1);
        });
    }
}

#[test]
fn maximum_interval_does_not_overflow_scan_or_rearm() {
    loom::model(|| {
        let r = Lookout {
            interval: Duration::MAX,
            ..Default::default()
        };
        let now = Instant::now();
        assert!(now.checked_add(r.interval).is_none());
        assert!(r.next(now) > now);
        assert!(r.rest(|| true));
        r.awake();
        assert_eq!(r.requests(), 1);
    });
}
