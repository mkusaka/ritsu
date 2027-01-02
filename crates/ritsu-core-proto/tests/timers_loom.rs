//! Every order in which threads add and cancel timers in one store. The store is production code.
#![cfg(not(miri))]
use loom::{
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    thread,
};
use std::{
    task::{Wake, Waker},
    time::{Duration, Instant},
};

#[path = "../../ritsu/src/core/timers.rs"]
#[allow(dead_code)]
mod timers;
use ritsu_core_proto::task;
// What it takes from the crate.
mod moving_core {
    pub(crate) use super::{sys, task};
}
mod sys {
    pub use loom::sync;
    pub mod time {
        static START: std::sync::LazyLock<std::time::Instant> =
            std::sync::LazyLock::new(std::time::Instant::now);
        pub fn now() -> std::time::Instant {
            *START
        }
    }
}

fn after(seconds: u64) -> Instant {
    sys::time::now() + Duration::from_secs(seconds)
}

/// Timers beside the count of what needs the event queue, as in the driver.
struct Counted(timers::Timers<One>, AtomicUsize);
struct One;
impl Counted {
    fn new() -> Arc<Self> {
        Arc::new(Self(timers::Timers::new(1), AtomicUsize::new(0)))
    }
    fn add(&self, seconds: u64) -> timers::Alarm {
        let take = || {
            self.1.fetch_add(1, SeqCst);
            One
        };
        let waker = Waker::noop().clone();
        self.0.add(Some(0), after(seconds), waker, take).0
    }
    fn end(&self, _: One) {
        self.1.fetch_sub(1, SeqCst);
    }
    fn cancel(&self, alarm: timers::Alarm) {
        if let Some(one) = self
            .0
            .cancel(alarm, cfg!(feature = "replacement-candidate"))
        {
            self.end(one);
        }
    }
    fn used(&self) -> usize {
        self.1.load(SeqCst)
    }
}

#[test]
fn a_tied_or_later_key_is_not_known_to_be_detached() {
    loom::model(|| {
        let shared = Counted::new();
        let first = shared.add(1);
        let tied = shared.add(1);
        let later = shared.add(2);
        shared.cancel(later);
        shared.cancel(tied);
        assert_eq!(shared.0.len(), 1);
        assert_eq!(shared.used(), 1);
        shared.cancel(first);
        assert_eq!(shared.used(), 0);
        shared.cancel(first);
        assert_eq!(shared.used(), 0);
    });
}

#[test]
fn a_full_gate_batch_preserves_the_next_due_key_and_its_credit() {
    loom::model(|| {
        let shared = Counted::new();
        for _ in 0..=timers::GATE_BATCH {
            shared.add(0);
        }
        let other = shared.clone();
        let enroll = thread::spawn(move || other.add(1));
        let mut batch = Vec::new();
        shared.0.take_batch(&mut batch, |one| shared.end(one));
        assert_eq!(batch.len(), timers::GATE_BATCH);
        assert_eq!(shared.0.first(), Some(after(0)));
        assert_eq!(shared.used(), 1);
        let last = enroll.join().unwrap();
        shared.0.take_batch(&mut batch, |one| shared.end(one));
        assert_eq!(batch.len(), timers::GATE_BATCH + 1);
        assert_eq!(shared.0.first(), Some(after(1)));
        shared.cancel(last);
        assert_eq!(shared.used(), 0);
    });
}

/// Whoever has a timer finds it counted, and nothing stays when all are gone.
#[test]
fn a_store_is_counted_while_it_has_a_timer() {
    loom::model(|| {
        let shared = Counted::new();
        let threads: Vec<_> = (1..=2)
            .map(|seconds| {
                let shared = shared.clone();
                thread::spawn(move || {
                    let alarm = shared.add(seconds);
                    assert_ne!(shared.used(), 0);
                    assert!(shared.0.first().unwrap() <= after(seconds));
                    shared.cancel(alarm);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(shared.used(), 0);
        assert!(shared.0.first().is_none());
    });
}

/// A waiter that sees a deadline is counted on, so it must not see it without the count.
#[test]
fn no_deadline_is_visible_without_the_count() {
    loom::model(|| {
        let shared = Counted::new();
        let other = shared.clone();
        // The other way round, Loom never lets the first look come after the timer.
        let looking = thread::spawn(move || {
            // The timer stays, so once it is visible it is counted for good.
            if other.0.first().is_some() {
                assert_eq!(other.used(), 1, "visible, but not counted");
            }
        });
        let alarm = shared.add(1);
        looking.join().unwrap();
        let other = shared.clone();
        let cancelling = thread::spawn(move || other.cancel(alarm));
        // Nothing is added now, so without a count there is no deadline any more.
        if shared.used() == 0 {
            assert!(shared.0.first().is_none(), "visible, but not counted");
        }
        cancelling.join().unwrap();
        assert_eq!(shared.used(), 0);
    });
}

/// The end of the driver sets its mark and then takes all timers. `source::alarm` adds one and then
/// reads the mark. So the timer is woken, or its owner puts it elsewhere.
#[test]
fn a_timer_added_during_the_close_is_taken_or_sees_the_mark() {
    loom::model(|| {
        let shared = Counted::new();
        let closed = Arc::new(AtomicUsize::new(0));
        let (other, mark) = (shared.clone(), closed.clone());
        let adding = thread::spawn(move || {
            other.add(1);
            mark.load(SeqCst) == 1
        });
        closed.store(1, SeqCst);
        let mut woken = Vec::new();
        shared.0.take_all(&mut woken);
        assert!(adding.join().unwrap() || woken.len() == 1, "nobody has it");
    });
}

#[test]
fn cancellation_or_expiration_owns_the_observer_once() {
    for skip_retired_lock in [false, true] {
        loom::model(move || {
            let timers = Arc::new(timers::Timers::new(1));
            let observer = Waker::noop().clone();
            let alarm = timers.add(Some(0), after(0), observer.clone(), || One).0;
            let other = timers.clone();
            let cancel = thread::spawn(move || other.cancel(alarm, skip_retired_lock).is_some());
            let mut fired = Vec::new();
            timers.take_due(&mut fired, |_| ());
            // With one timer, cancellation returns the store's token iff it won.
            assert_eq!(fired.len() + usize::from(cancel.join().unwrap()), 1);
            assert!(fired.iter().all(|w| w.will_wake(&observer)));
            assert!(timers.first().is_none());
        });
    }
}

#[derive(Default)]
struct Observer(AtomicUsize);
impl Wake for Observer {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}

fn observer() -> Waker {
    Waker::from(std::sync::Arc::new(Observer::default()))
}

#[test]
fn dropping_a_waker_can_cancel_another_timer() {
    struct Cancel(Arc<Counted>, timers::Alarm);
    impl Wake for Cancel {
        fn wake(self: std::sync::Arc<Self>) {
            panic!("the timer was cancelled");
        }
    }
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.cancel(self.1);
        }
    }
    loom::model(|| {
        let shared = Counted::new();
        let waker = Waker::from(std::sync::Arc::new(Cancel(shared.clone(), shared.add(2))));
        let (alarm, _) = shared.0.add(Some(0), after(1), waker, || unreachable!());
        shared.cancel(alarm);
        assert_eq!(shared.used(), 0);
        assert_eq!(shared.0.len(), 0);
    });
}

#[test]
fn saturated_hint_and_equal_deadlines() {
    loom::model(|| {
        let shared = Counted::new();
        let far = shared.add(u64::MAX / 1_000_000_000 + 1);
        assert_eq!(
            shared.0.first(),
            Some(after(0) + Duration::from_nanos(u64::MAX - 1))
        );
        let mut batch = Vec::new();
        let observers = [observer(), observer()];
        for waker in &observers {
            shared
                .0
                .add(Some(0), after(0), waker.clone(), || unreachable!());
        }
        shared.0.take_due(&mut batch, |one| shared.end(one));
        assert_eq!(batch.len(), 2);
        assert!(batch[0].will_wake(&observers[0]));
        assert!(batch[1].will_wake(&observers[1]));
        assert_eq!(shared.0.len(), 1);
        shared.cancel(far);
        assert_eq!(shared.used(), 0);
    });
}

/// An old alarm may already be in the wake batch. Neither its cancellation
/// nor a delayed renewal may reach the new observer, even at the same time.
#[test]
fn reset_while_firing() {
    for store in [Some(0), None] {
        loom::model(move || {
            let shared = Counted::new();
            let old = shared.add(0);
            let other = shared.clone();
            let firing = thread::spawn(move || {
                let mut batch = Vec::new();
                other.0.take_due(&mut batch, |one| other.end(one));
                batch
            });
            shared.cancel(old);
            let calls = std::sync::Arc::new(Observer::default());
            let new = Waker::from(calls.clone());
            shared.0.add(store, after(0), new.clone(), || {
                shared.1.fetch_add(1, SeqCst);
                One
            });
            assert!(!shared.0.renew(old, &observer()));
            shared.cancel(old);
            let mut batch = firing.join().unwrap();
            shared.0.take_due(&mut batch, |one| shared.end(one));
            assert_eq!(batch.iter().filter(|w| w.will_wake(&new)).count(), 1);
            assert!(batch.len() <= 2);
            for waker in batch {
                waker.wake();
            }
            assert_eq!(calls.0.load(SeqCst), 1);
            assert_eq!(shared.0.len(), 0);
            assert_eq!(shared.used(), 0);
        });
    }
}

#[test]
fn renewal_races_the_due_batch() {
    loom::model(|| {
        let shared = Counted::new();
        let alarm = shared.add(0);
        let other = shared.clone();
        let firing = thread::spawn(move || {
            let mut batch = Vec::new();
            other.0.take_due(&mut batch, |one| other.end(one));
            batch
        });
        let new = observer();
        let renewed = shared.0.renew(alarm, &new);
        let batch = firing.join().unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].will_wake(&new), renewed);
        assert_eq!(shared.used(), 0);
    });
}

/// One thread fires what is due while another one cancels it.
#[test]
fn a_timer_is_fired_or_cancelled_and_leaves_no_count() {
    loom::model(|| {
        let shared = Counted::new();
        let alarm = shared.add(0);
        let other = shared.clone();
        let firing = thread::spawn(move || {
            let mut wakers = Vec::new();
            other.0.take_due(&mut wakers, |one| other.end(one));
            wakers.len()
        });
        shared.cancel(alarm);
        assert!(firing.join().unwrap() <= 1);
        assert_eq!(shared.used(), 0);
        assert!(shared.0.first().is_none());
    });
}
