//! Inspection, retry and the last all-asleep sample. The Loom runtime queue ignores deadlines, so record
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
    interrupt: Condvar,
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
        self.interrupt.notify_one();
    }
}

#[derive(Default)]
struct Lookout {
    interval: Duration,
    help: sys::sync::atomic::AtomicU64,
    resting: loom::sync::atomic::AtomicBool,
    rearm: Mutex<()>,
    deadline: Mutex<rest::Deadline>,
    calls: Mutex<()>,
    ready: Condvar,
    outer: Queue,
}
impl Lookout {
    fn requests(&self) -> usize {
        *self.outer.requests.lock().unwrap()
    }
}

// Worker 0 blocks with one child. Worker 1 can consume the hint and
// block before stealing. Worker 2 remains available for the next scan.
fn retry_help(retry: bool) {
    loom::model(move || {
        let r = Arc::new(Lookout::default());
        let mut victim = rest::Inspection::default();
        let now = Instant::now();
        let mut quiet = now;
        let (stalled, waiting) = victim.sample(true, (1, true), &mut quiet, now);
        assert!(!stalled && waiting);
        r.request(1);
        let peer = r.clone();
        let first = thread::spawn(move || peer.take(1));
        // Another victim's request must not overwrite ours.
        r.request(1 << 2);
        let claimed = r.take(2);
        let taken = first.join().unwrap();
        assert_eq!((taken | claimed) & 1, 1);
        assert_eq!(taken & claimed, 0);
        let later = now + Duration::from_millis(50);
        let (stalled, waiting) = victim.sample(true, (1, claimed == 0), &mut quiet, later);
        assert!(stalled && !rest::quiet_enough(later, quiet));
        if retry && waiting {
            r.request(1);
        }
        assert_eq!(claimed + r.take(2), 1, "lost persistent child");
    });
}

#[test]
fn a_blocked_helper_does_not_spend_the_last_hint() {
    retry_help(true);
}

#[test]
#[should_panic(expected = "lost persistent child")]
fn a_one_shot_hint_can_be_lost() {
    retry_help(false);
}

#[test]
fn a_turn_between_sleeping_samples_extends_the_finite_wait() {
    let mut worker = rest::Inspection::default();
    let mut quiet = Instant::now();
    let later = quiet + Duration::from_millis(50);
    assert!(rest::quiet_enough(later, quiet));
    assert_eq!(
        worker.sample(false, (1, false), &mut quiet, later),
        (false, false)
    );
    assert!(!rest::quiet_enough(later, quiet));
    assert!(rest::quiet_enough(later + Duration::from_millis(50), quiet));
}

fn two_departures(early_clear: bool) {
    for movable in [true, false] {
        loom::model(move || {
            let mut r = Lookout::default();
            r.outer.movable = movable;
            let r = Arc::new(r);
            assert!(r.rest(|| true));
            // Both workers have left their bits. Either can reach awake first.
            let depart = move |r: &Lookout| {
                if early_clear {
                    // The former exchange handed off before the queue request.
                    if r.resting.load(SeqCst)
                        && r.resting.swap(false, SeqCst)
                        && !r.outer.set_alarm(|| Some(Instant::now()))
                    {
                        r.outer.notify();
                    }
                } else {
                    r.awake();
                }
                r.requests()
            };
            let other = r.clone();
            let worker = thread::spawn(move || depart(&other));
            let here = depart(&r);
            let there = worker.join().unwrap();
            assert_eq!((here, there), (1, 1), "uncovered callback");
            assert_eq!(r.requests(), 1);
        });
    }
}

#[test]
fn two_departures_are_covered_before_either_callback() {
    two_departures(false);
}

#[test]
#[should_panic(expected = "uncovered callback")]
fn clearing_rest_before_delivery_exposes_the_other_worker() {
    two_departures(true);
}

#[derive(Clone, Copy)]
enum Order {
    Normal,
    Late,
    NoRecheck,
}

struct Worker<'a> {
    lookout: &'a Lookout,
    fail: bool,
    order: Order,
    waits: usize,
}
impl duty::Sleeper for Worker<'_> {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut marks::Me) -> bool {
        self.fail
    }
    fn waits_at(&mut self, _: &mut marks::Me, _: usize) -> bool {
        false
    }
    fn wait(&mut self, _: &mut marks::Me) {
        self.waits += 1;
    }
    fn awake(&mut self) {
        if !matches!(self.order, Order::Late) {
            self.lookout.awake();
        }
    }
}

fn sample(order: Order, fail: bool) {
    loom::model(move || {
        let (duty, mut seats) = duty::Duty::new(1);
        let duty = Arc::new(duty);
        let r = Arc::new(Lookout::default());
        let (watch, mask) = (r.clone(), duty.clone());
        let watcher = thread::spawn(move || {
            let mut quiet = Instant::now();
            let now = quiet + Duration::from_millis(50);
            let all = mask.sleepers() == 1;
            let mut prior = rest::Inspection::default();
            let (_, waiting) = prior.sample(!all, (0, true), &mut quiet, now);
            if waiting {
                watch.request(1);
            }
            all && rest::quiet_enough(now, quiet)
                && watch.rest(|| matches!(order, Order::NoRecheck) || mask.sleepers() == 1)
        });
        let mut worker = Worker {
            lookout: &r,
            fail,
            order,
            waits: 0,
        };
        duty.sleep(&mut seats[0], &mut worker, false);
        // Snapshot at user entry: a later request cannot rescue a stuck poll.
        let before_user = r.requests();
        if matches!(order, Order::Late) {
            r.awake();
        }
        let dropped_deadline = watcher.join().unwrap();
        assert_eq!(worker.waits, usize::from(!fail));
        assert!(
            !dropped_deadline || before_user == 1,
            "lost re-arm before user code"
        );
        assert!(r.requests() <= 1);
        if dropped_deadline {
            assert_eq!(r.take(1), 0, "rest with an outstanding inspection");
        }
    });
}

#[test]
fn sample_races_park_and_failed_park() {
    sample(Order::Normal, false);
    sample(Order::Normal, true);
}

#[test]
#[should_panic(expected = "lost re-arm before user code")]
fn rearming_after_user_code_is_too_late() {
    sample(Order::Late, true);
}

#[test]
#[should_panic(expected = "lost re-arm before user code")]
fn skipping_the_second_mask_read_loses_a_departure() {
    sample(Order::NoRecheck, false);
}

#[test]
fn immediate_resleep_cannot_spend_the_previous_alarm_twice() {
    loom::model(|| {
        let (duty, mut seats) = duty::Duty::new(1);
        let duty = Arc::new(duty);
        let r = Arc::new(Lookout::default());
        let (watch, mask) = (r.clone(), duty.clone());
        let watcher = thread::spawn(move || {
            let mut rests = 0;
            for _ in 0..2 {
                if mask.sleepers() == 1 && watch.rest(|| mask.sleepers() == 1) {
                    rests += 1;
                    // Consume this interrupt before sampling again.
                    watch.outer.wait_for(rests);
                }
            }
            rests
        });
        let mut worker = Worker {
            lookout: &r,
            fail: false,
            order: Order::Normal,
            waits: 0,
        };
        for _ in 0..2 {
            duty.sleep(&mut seats[0], &mut worker, false);
        }
        let requests = r.requests();
        assert_eq!(watcher.join().unwrap(), requests);
    });
}

impl Queue {
    fn wait_for(&self, count: usize) {
        let mut seen = self.requests.lock().unwrap();
        while *seen < count {
            seen = self.interrupt.wait(seen).unwrap();
        }
    }
}

#[test]
fn shutdown_interrupt_survives_rest_and_wait_entry() {
    loom::model(|| {
        let r = Arc::new(Lookout::default());
        let closer = r.clone();
        let stop = thread::spawn(move || closer.stop());
        assert!(r.rest(|| true));
        r.outer.wait_for(1);
        stop.join().unwrap();
        assert_eq!(r.requests(), 1);
    });
}

// The real task word grants a right, not permission to skip Begin or the
// phase check. A duplicate wake races cancellation while the worker holds it.
fn after_selection(recheck: bool) {
    use ritsu_core_loom::{
        closing::{Phase, Stage},
        task::{self, Runnable, Schedule},
    };
    use std::{future::poll_fn, task::Poll};

    struct Header(Arc<Mutex<Option<Runnable<Header>>>>);
    impl Schedule for Header {
        fn schedule(task: Runnable<Self>) {
            let slot = task.header().0.clone();
            assert!(slot.lock().unwrap().replace(task).is_none());
        }
    }
    for close in [false, true] {
        loom::model(move || {
            let phase = Arc::new(Phase::default());
            let slot = Arc::new(Mutex::new(None));
            let saved = Arc::new(Mutex::new(None));
            let first = saved.clone();
            let (task, handle) = task::new(
                poll_fn(move |cx| {
                    *first.lock().unwrap() = Some(cx.waker().clone());
                    Poll::<()>::Pending
                }),
                Header(slot.clone()),
            );
            let reference = task.reference();
            assert!(task.run().is_none());
            let waker = saved.lock().unwrap().take().unwrap();
            waker.wake_by_ref();
            let selected = slot.lock().unwrap().take().unwrap();
            let end = phase.clone();
            let stop = thread::spawn(move || {
                if close {
                    end.raise(Stage::Ending)
                } else {
                    reference.abort()
                }
            });
            waker.wake();
            stop.join().unwrap();
            if recheck && phase.now() == Stage::Ending {
                drop(selected);
            } else {
                assert!(selected.run().is_none());
            }
            let repolled = saved.lock().unwrap().take().is_some();
            assert!(!repolled, "poll after stop");
            assert!(handle.is_finished() && slot.lock().unwrap().is_none());
        });
    }
}

#[test]
fn selection_is_not_poll_permission() {
    after_selection(true);
}

#[test]
#[should_panic(expected = "poll after stop")]
fn missing_shutdown_recheck_polls_after_close() {
    after_selection(false);
}

// One searcher consumed the last hint but stopped before taking the queue.
// Another worker fails to park and publishes behind its next blocking poll.
// A waiter that sampled empty can reach the alarm lock after the producer's
// timer has already expired. Replacing it then consumes the unread edge.
fn late_publication(recheck: bool) {
    for movable in [true, false] {
        loom::model(move || {
            let now = Instant::now();
            let fast = now + Duration::from_micros(700);
            let r = Arc::new(Lookout {
                interval: Duration::from_millis(4),
                outer: Queue {
                    movable,
                    ..Default::default()
                },
                ..Default::default()
            });
            r.request(1);
            assert_eq!(r.take(1), 1);
            r.deadline.lock().unwrap().scan = Some(now);
            assert!(r.begin(now));
            let first = r.recheck(None);
            let empty = first();
            let producer = r.clone();
            let worker = thread::spawn(move || {
                let (duty, mut seats) = duty::Duty::new(1);
                let mut worker = Worker {
                    lookout: &producer,
                    fail: true,
                    order: Order::Normal,
                    waits: 0,
                };
                duty.sleep(&mut seats[0], &mut worker, false);
                assert_eq!(worker.waits, 0);
                producer.publish(now);
                assert_eq!(producer.requests(), 1);
            });
            let armed = r.requests() != 0;
            let due = if recheck { first() } else { empty };
            worker.join().unwrap();
            if armed && movable {
                assert_eq!(due, Some(fast), "overwrote producer alarm");
            }
            assert_eq!(r.recheck(None)(), Some(fast));
            assert!(!r.begin(fast - Duration::from_nanos(1)));
            assert!(r.begin(fast));
            // Retry the unclaimed task; an assisted timer can be earlier still.
            assert!(r.shorten(fast));
            let timer = fast + Duration::from_micros(100);
            assert_eq!(r.recheck(Some(timer))(), Some(timer));
            assert_eq!(r.recheck(None)(), Some(fast + Duration::from_micros(700)));
        });
    }
}

#[test]
fn failed_park_and_late_publication_keep_the_earlier_alarm() {
    late_publication(true);
}

#[test]
#[should_panic(expected = "overwrote producer alarm")]
fn stale_empty_scan_loses_the_producer_alarm() {
    late_publication(false);
}

#[test]
fn maximum_interval_does_not_overflow_scan_or_rearm() {
    loom::model(|| {
        let r = Lookout {
            interval: Duration::MAX,
            outer: Queue {
                movable: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let now = Instant::now();
        assert!(now.checked_add(r.interval).is_none());
        assert_eq!(r.next(now), now + Duration::from_secs(100 * 365 * 86_400));
        assert!(r.rest(|| true));
        r.awake();
        assert_eq!(r.requests(), 1);
    });
}
