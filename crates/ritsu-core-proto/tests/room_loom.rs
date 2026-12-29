//! Targeted stock and cancellation races beyond the generated room histories.
#![cfg(not(miri))]
use loom::{
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    thread,
};
use ritsu_core_loom::room::{NoRoom, Room};
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

struct Calls(AtomicUsize);
impl Wake for Calls {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn closing_while_a_served_waiter_leaves_conserves_its_unit() {
    loom::model(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take_at(0));
        let mut first = room.take(1);
        let mut next = room.take(1);
        let served = Arc::new(Calls(AtomicUsize::new(0)));
        let calls = Arc::new(Calls(AtomicUsize::new(0)));
        let first_waker = Waker::from(served.clone());
        let waker = Waker::from(calls.clone());
        let mut cx = Context::from_waker(&waker);
        let mut first_cx = Context::from_waker(&first_waker);
        assert!(Pin::new(&mut first).poll(&mut first_cx).is_pending());
        assert!(Pin::new(&mut next).poll(&mut cx).is_pending());
        room.give_back_at(0).run();
        assert_eq!(served.0.load(SeqCst), 1);
        assert_eq!(calls.0.load(SeqCst), 0);
        let cancel = thread::spawn(move || drop(first));
        room.close().run();
        cancel.join().unwrap();
        assert_eq!(served.0.load(SeqCst), 1);
        assert_eq!(calls.0.load(SeqCst), 1);
        match Pin::new(&mut next).poll(&mut cx) {
            Poll::Ready(Ok(())) => {
                assert_eq!(room.used(), 1);
                room.give_back(1).run();
            }
            Poll::Ready(Err(NoRoom::Closed)) => {}
            result => panic!("second waiter did not settle: {result:?}"),
        }
        assert_eq!(room.used(), 0);
        assert!(!room.try_take_at(0));
    });
}

#[test]
fn sampling_a_moving_unit_at_maximum_capacity() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(usize::MAX, 2, 2));
        assert!(room.try_take(1));
        room.give_back_at(0).run();
        let other = room.clone();
        let moving = thread::spawn(move || {
            assert!(other.try_take_at(0));
            other.give_back_at(1).run();
        });
        assert!(room.used() <= 1);
        moving.join().unwrap();
        assert_eq!(room.used(), 0);
    });
}

// Do not inherit a sampling limit from another Loom run.
fn exhaustive(check: impl Fn() + Send + Sync + 'static) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = None;
    model.max_permutations = None;
    model.max_duration = None;
    model.checkpoint_file = None;
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runs = count.clone();
    model.check(move || {
        check();
        runs.fetch_add(1, SeqCst);
    });
    eprintln!("{} complete executions", count.load(SeqCst));
}

/// One unit is always free, but it moves: the other thread gives its own back at one part and takes
/// the one at the other part. Three moves keep it ahead of somebody who looks at both parts twice.
#[test]
fn a_unit_that_moves_while_somebody_looks_is_found() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(6);
    model.check(|| {
        let room = Arc::new(Room::with_batch(2, 2, 2));
        assert!(room.try_take(2));
        room.give_back_at(1).run();
        let shared = room.clone();
        let taker = thread::spawn(move || assert!(shared.try_take_at(0), "there was always one"));
        for part in [0, 1, 0] {
            room.give_back_at(part).run();
            // The other thread can have it by now.
            if !room.try_take_at(1 - part) {
                break;
            }
        }
        taker.join().unwrap();
    });
}
