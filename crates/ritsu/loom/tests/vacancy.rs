//! The capacity wait queue behind spawn_wait, compiled with Loom types. A
//! slot must never stay free next to a waiter that nobody woke.
use loom::{
    sync::{
        atomic::{fence, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
};
use std::task::{Wake, Waker};

struct RejectedWake;
impl Wake for RejectedWake {
    fn wake(self: std::sync::Arc<Self>) {
        std::panic::panic_any(RejectedWake);
    }
}

// Contain only the injected failure. Model errors and other panics must
// still fail the test even if they arise inside a notification.
fn isolated<T>(f: impl FnOnce() -> T) -> Result<T, ()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => Ok(value),
        Err(error) if error.is::<RejectedWake>() => Err(()),
        Err(error) => std::panic::resume_unwind(error),
    }
}
#[path = "../../src/runtime/vacancy.rs"]
mod vacancy;
use vacancy::{Ticket, Vacancy};

// Counts deliveries. It is read only after joining, so it adds no ordering.
#[derive(Default)]
struct Parent(std::sync::atomic::AtomicUsize);
impl Wake for Parent {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
impl Parent {
    fn woken(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed) != 0
    }
}

// The same orderings as a lease bit.
#[derive(Default)]
struct Slots(AtomicUsize);
impl Slots {
    fn release(&self, vacancy: &Vacancy) {
        self.0.fetch_add(1, Ordering::Release);
        vacancy.released();
    }
    fn claim(&self) -> bool {
        let mut free = self.0.load(Ordering::Relaxed);
        while free != 0 {
            match self
                .0
                .compare_exchange(free, free - 1, Ordering::Acquire, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(actual) => free = actual,
            }
        }
        false
    }
}

struct Waiter {
    ticket: Ticket,
    parent: std::sync::Arc<Parent>,
}
impl Waiter {
    fn new(vacancy: &Arc<Vacancy>) -> Self {
        Self {
            ticket: Ticket::new(vacancy.clone()),
            parent: Default::default(),
        }
    }
    fn attempt(&mut self, slots: &Slots) -> bool {
        self.ticket.register(Waker::from(self.parent.clone()));
        slots.claim()
    }
}

#[test]
fn registration_or_release_sees_the_other() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let (events, free) = (vacancy.clone(), slots.clone());
        let releaser = thread::spawn(move || free.release(&events));
        let mut waiter = Waiter::new(&vacancy);
        let claimed = waiter.attempt(&slots);
        releaser.join().unwrap();
        assert!(claimed || waiter.parent.woken());
        assert!(claimed || waiter.attempt(&slots));
    });
}

#[test]
fn a_departing_waiter_passes_its_wakeup_on() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let mut first = Waiter::new(&vacancy);
        let mut second = Waiter::new(&vacancy);
        assert!(!first.attempt(&slots));
        assert!(!second.attempt(&slots));
        let (events, free) = (vacancy.clone(), slots.clone());
        let releaser = thread::spawn(move || free.release(&events));
        drop(first);
        releaser.join().unwrap();
        assert!(second.parent.woken());
        assert!(second.attempt(&slots));
    });
}

#[test]
fn two_releases_serve_two_waiters_or_wake_the_loser() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let mut parked = Waiter::new(&vacancy);
        assert!(!parked.attempt(&slots));
        let (events, free) = (vacancy.clone(), slots.clone());
        let releaser = thread::spawn(move || {
            free.release(&events);
            free.release(&events);
        });
        // Arrives late, may take the slot meant for the parked waiter, and
        // leaves the line on success.
        let mut late = Waiter::new(&vacancy);
        let claimed = late.attempt(&slots);
        let watch = late.parent.clone();
        if claimed {
            drop(late);
            releaser.join().unwrap();
        } else {
            releaser.join().unwrap();
            assert!(watch.woken());
            assert!(late.attempt(&slots));
        }
        assert!(parked.parent.woken());
        assert!(parked.attempt(&slots));
    });
}

#[test]
fn closure_reaches_a_registering_waiter() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let closed = Arc::new(AtomicUsize::new(0));
        let (events, flag) = (vacancy.clone(), closed.clone());
        let closer = thread::spawn(move || {
            flag.store(1, Ordering::Release);
            events.closed();
        });
        let mut waiter = Waiter::new(&vacancy);
        waiter.ticket.register(Waker::from(waiter.parent.clone()));
        let seen = closed.load(Ordering::Acquire) != 0;
        closer.join().unwrap();
        assert!(seen || waiter.parent.woken());
    });
}

// Production keeps a second queue for each worker and shares the fence.
#[test]
fn one_fence_covers_the_queue_of_the_worker_too() {
    loom::model(|| {
        let shared = Arc::new(Vacancy::default());
        let pinned = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let (events, own, free) = (shared.clone(), pinned.clone(), slots.clone());
        let releaser = thread::spawn(move || {
            free.release(&events);
            own.offered();
        });
        let mut waiter = Waiter::new(&pinned);
        let claimed = waiter.attempt(&slots);
        releaser.join().unwrap();
        assert!(claimed || waiter.parent.woken());
        assert!(claimed || waiter.attempt(&slots));
    });
}

// Both maps initially contain ticket one. The first callback synchronously
// consumes the advertised credit. Dropping a selected pinned waiter must
// still pass its notification to the next pinned observer.
#[test]
fn a_reentrant_global_claim_cannot_suppress_a_pinned_handoff() {
    struct Claim(Arc<Slots>);
    impl Wake for Claim {
        fn wake(self: std::sync::Arc<Self>) {
            assert!(self.0.claim());
        }
    }

    loom::model(|| {
        let global = Arc::new(Vacancy::default());
        let pinned = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let mut first = Ticket::new(global.clone());
        first.register(Waker::from(std::sync::Arc::new(Claim(slots.clone()))));
        let mut departing = Waiter::new(&pinned);
        let mut survivor = Waiter::new(&pinned);
        assert!(!departing.attempt(&slots));
        assert!(!survivor.attempt(&slots));

        let (events, own, free) = (global.clone(), pinned.clone(), slots.clone());
        let publisher = thread::spawn(move || {
            free.release(&events);
            own.offered();
        });
        drop(departing);
        publisher.join().unwrap();

        assert!(survivor.parent.woken());
        assert!(!survivor.attempt(&slots));
        slots.release(&global);
        pinned.offered();
        assert_eq!(
            survivor.parent.0.load(std::sync::atomic::Ordering::Relaxed),
            2
        );
        assert!(survivor.attempt(&slots));
        assert!(!slots.claim());
    });
}

// Use a real condition variable in the model. A count inspected after
// joining the releaser would hide a missed wake between scan and sleep.
struct DrainBell {
    rung: Mutex<bool>,
    changed: loom::sync::Condvar,
}

impl Wake for DrainBell {
    fn wake(self: std::sync::Arc<Self>) {
        *self.rung.lock().unwrap() = true;
        self.changed.notify_one();
    }
}

impl DrainBell {
    fn consume(&self) {
        let mut rung = self.rung.lock().unwrap();
        while !*rung {
            rung = self.changed.wait(rung).unwrap();
        }
        *rung = false;
    }
}

#[test]
fn graceful_drain_rechecks_the_last_release_after_a_refused_waiter() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let mut refused = Waiter::new(&vacancy);
        assert!(!refused.attempt(&slots));
        vacancy.closed();
        assert!(refused.parent.woken());

        // A waiter awakened by refusal re-registers under its old ticket.
        // It cannot claim, and passes on a selected wake when it leaves.
        refused.ticket.register(Waker::from(refused.parent.clone()));
        let (events, free) = (vacancy.clone(), slots.clone());
        let worker = thread::spawn(move || free.release(&events));
        let bell = std::sync::Arc::new(DrainBell {
            rung: Mutex::new(false),
            changed: loom::sync::Condvar::new(),
        });
        let mut ticket = Ticket::new(vacancy);
        ticket.register(Waker::from(bell.clone()));
        let held = slots.claim();
        drop(refused);
        if !held {
            bell.consume();
            ticket.register(Waker::from(bell.clone()));
            assert!(slots.claim());
        }
        worker.join().unwrap();
        assert!(!slots.claim());
    });
}

#[test]
fn a_failed_release_racing_with_withdrawal_still_reaches_a_live_waiter() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let slots = Arc::new(Slots::default());
        let mut broken = [Ticket::new(vacancy.clone()), Ticket::new(vacancy.clone())];
        for ticket in &mut broken {
            ticket.register(Waker::from(std::sync::Arc::new(RejectedWake)));
        }
        let mut leaving = Waiter::new(&vacancy);
        let mut next = Waiter::new(&vacancy);
        let mut later = Waiter::new(&vacancy);
        assert!(!leaving.attempt(&slots));
        assert!(!next.attempt(&slots));
        assert!(!later.attempt(&slots));
        let (events, free) = (vacancy.clone(), slots.clone());
        let releaser = thread::spawn(move || free.release(&events));
        drop(leaving);
        releaser.join().unwrap();
        assert!(next.parent.woken());
        assert!(!later.parent.woken());
        assert!(next.attempt(&slots));
        assert!(!slots.claim());
    });
}

// A shutdown looks whether anybody waits before it starts a thread to tell them.
#[test]
fn a_shutdown_that_finds_nobody_has_closed_before_the_scan() {
    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let inbox = Arc::new(Mutex::new(false));
        let (line, closed) = (vacancy.clone(), inbox.clone());
        let shutdown = thread::spawn(move || {
            *closed.lock().unwrap() = true;
            if !line.is_empty() {
                line.closed();
            }
        });
        let mut waiter = Waiter::new(&vacancy);
        waiter.ticket.register(Waker::from(waiter.parent.clone()));
        let refused = *inbox.lock().unwrap();
        shutdown.join().unwrap();
        assert!(refused || waiter.parent.woken());
    });
}

#[test]
fn two_releases_cross_a_rearmed_failure_without_revisiting_the_old_key() {
    struct Rearm {
        ticket: Arc<Mutex<Ticket>>,
        replacement: std::sync::Arc<Parent>,
    }
    impl Wake for Rearm {
        fn wake(self: std::sync::Arc<Self>) {
            let wake = Waker::from(self.replacement.clone());
            self.ticket.lock().unwrap().register(wake);
            std::panic::panic_any(RejectedWake);
        }
    }

    loom::model(|| {
        let vacancy = Arc::new(Vacancy::default());
        let first = Arc::new(Mutex::new(Ticket::new(vacancy.clone())));
        let replacement = std::sync::Arc::<Parent>::default();
        let wake = Waker::from(std::sync::Arc::new(Rearm {
            ticket: first.clone(),
            replacement: replacement.clone(),
        }));
        first.lock().unwrap().register(wake);
        let mut second = Waiter::new(&vacancy);
        let mut third = Waiter::new(&vacancy);
        let slots = Slots::default();
        assert!(!second.attempt(&slots));
        assert!(!third.attempt(&slots));

        // Check selection only. A scan may still lose to another submitter.
        let other = vacancy.clone();
        let releaser = thread::spawn(move || other.released());
        vacancy.released();
        releaser.join().unwrap();

        // The other release can see the replacement or beat its
        // registration. Only it can select the rearmed first ticket.
        assert!(second.parent.woken());
        assert_ne!(replacement.woken(), third.parent.woken());
    });
}
