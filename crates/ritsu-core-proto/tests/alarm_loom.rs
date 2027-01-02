//! Every order in which a waiter and a thread with an earlier timer set the alarm of a queue
//! while time passes. The alarm is production code, and the timer of the kernel is modeled.
#![cfg(not(miri))]
use loom::{
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc, Mutex,
    },
    thread,
};
use std::time::{Duration, Instant};

#[path = "../src/sys/alarm.rs"]
mod alarm;
#[path = "../../ritsu/src/core/timers.rs"]
#[allow(dead_code)]
mod timers;
use ritsu_core_proto::task;
mod moving_core {
    pub(crate) use super::{sys, task};
}
mod sys {
    pub(super) use super::{sync, time};
}
// What it takes from its parent.
use loom::sync;
mod time {
    pub fn now() -> std::time::Instant {
        super::at(super::CLOCK.load(super::SeqCst))
    }
}

const DAY: Duration = Duration::from_secs(86_400);
static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
loom::lazy_static! {
    /// Seconds since START.
    static ref CLOCK: AtomicU64 = AtomicU64::new(0);
}
fn at(seconds: u64) -> Instant {
    *START + Duration::from_secs(seconds)
}

#[derive(Default)]
struct World {
    alarm: alarm::Alarm,
    timers: Mutex<Vec<u64>>,
    /// When the timer of the kernel goes off. Setting it forgets an earlier time, also one
    /// that has passed.
    kernel: Mutex<Option<Instant>>,
}
impl World {
    fn update(&self) {
        let first = || self.timers.lock().unwrap().iter().min().map(|due| at(*due));
        self.alarm.update(first, |due, left| {
            assert!(!left.is_zero(), "that would switch it off");
            *self.kernel.lock().unwrap() = Some(due);
        });
    }
}

#[test]
fn the_alarm_never_ends_later_than_the_first_timer() {
    for (later, earlier) in [(9, 1), (2, 1), (1, 1)] {
        loom::model(move || {
            let world = Arc::new(World::default());
            world.timers.lock().unwrap().push(later);
            let (waiter, adder) = (world.clone(), world.clone());
            // Goes to sleep, with a timer that it has seen before.
            let waiter = thread::spawn(move || waiter.update());
            let adder = thread::spawn(move || {
                adder.timers.lock().unwrap().push(earlier);
                adder.update();
            });
            // Perhaps before the alarm is set, or between the two.
            CLOCK.store(1, SeqCst);
            waiter.join().unwrap();
            adder.join().unwrap();
            let kernel = *world.kernel.lock().unwrap();
            assert!(kernel.is_some_and(|due| due <= at(earlier)), "{kernel:?}");
        });
    }
}

/// A waiter may read the destination before the move and the source after it.
/// The adder's update must cover that split scan.
#[test]
fn an_earlier_reset_moves_between_stores_during_the_scan() {
    use std::task::Waker;
    loom::model(|| {
        let timers = Arc::new(timers::Timers::new(1));
        let alarm = Arc::new(alarm::Alarm::default());
        let kernel = Arc::new(Mutex::new(None));
        let (old, _) = timers.add(None, at(8), Waker::noop().clone(), || ());
        let waiter = {
            let (timers, alarm, kernel) = (timers.clone(), alarm.clone(), kernel.clone());
            thread::spawn(move || {
                alarm.update(
                    || timers.first(),
                    |due, _| *kernel.lock().unwrap() = Some(due),
                );
            })
        };
        assert_eq!(
            timers.cancel(old, cfg!(feature = "replacement-candidate")),
            Some(())
        );
        let (_, first) = timers.add(Some(0), at(1), Waker::noop().clone(), || ());
        assert!(first);
        alarm.update(
            || timers.first(),
            |due, _| *kernel.lock().unwrap() = Some(due),
        );
        waiter.join().unwrap();
        assert_eq!(*kernel.lock().unwrap(), Some(at(1)));
        CLOCK.store(1, SeqCst);
        let mut batch = Vec::new();
        timers.take_due(&mut batch, |()| {});
        assert_eq!(batch.len(), 1);
        assert_eq!(timers.first(), None);
    });
}

#[test]
fn registration_during_scan() {
    use std::task::Waker;
    loom::model(|| {
        let timers = Arc::new(timers::Timers::new(2));
        let alarm = Arc::new(alarm::Alarm::default());
        let kernel = Arc::new(Mutex::new(None));
        let (old, _) = timers.add(None, at(1), Waker::noop().clone(), || ());
        let waiter = {
            let (timers, alarm, kernel) = (timers.clone(), alarm.clone(), kernel.clone());
            thread::spawn(move || {
                alarm.update(
                    || timers.first(),
                    |due, _| *kernel.lock().unwrap() = Some(due),
                );
            })
        };
        let (_, first) = timers.add(Some(0), at(2), Waker::noop().clone(), || ());
        if timers::deadline::hasten(first, Some(0), || Some(1)).is_some() {
            alarm.update(
                || timers.first(),
                |due, _| *kernel.lock().unwrap() = Some(due),
            );
        }
        assert_eq!(
            timers.cancel(old, cfg!(feature = "replacement-candidate")),
            Some(())
        );
        waiter.join().unwrap();
        assert_eq!(timers.first(), Some(at(2)));
        assert!(kernel.lock().unwrap().is_some_and(|due| due <= at(2)));
    });
}

#[test]
fn a_long_wait_rearms_after_the_kernel_limit() {
    loom::model(|| {
        let day = DAY.as_secs();
        let alarm = alarm::Alarm::default();
        let mut requests = Vec::new();
        for now in [0, day, 2 * day] {
            CLOCK.store(now, SeqCst);
            alarm.update(
                || Some(at(2 * day + 1)),
                |due, left| {
                    assert_eq!(due, at(now) + left);
                    requests.push(left.as_secs());
                },
            );
        }
        assert_eq!(requests, [day, day, 1]);
    });
}

#[test]
fn a_cancelled_timer_costs_no_call() {
    loom::model(|| {
        let world = World::default();
        let mut calls = 0;
        for due in [30, 31, 32] {
            // Each request adds a timeout and cancels it.
            world.alarm.update(|| Some(at(due)), |_, _| calls += 1);
        }
        world.alarm.update(|| None, |_, _| calls += 1);
        assert_eq!(calls, 1);
        CLOCK.store(30, SeqCst);
        world.alarm.update(|| Some(at(60)), |_, _| calls += 1);
        assert_eq!(calls, 2, "the first one has gone off");
        world
            .alarm
            .update(|| Some(at(20)), |_, left| assert_eq!(left.as_nanos(), 1));
    });
}
