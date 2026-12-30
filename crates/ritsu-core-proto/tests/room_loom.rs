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

#[test]
fn refill_stop_and_cancel_leave_a_fitting_head_awake() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(3, 2, 2));
        assert!(room.try_take(1));
        let other = room.clone();
        let refill = thread::spawn(move || {
            // Part zero starts empty. A successful refill stocks one extra unit.
            if other.try_take_at(0) {
                other.give_back_at(1).run();
            }
        });

        // Keep the last unit until both tickets have registered. Cancellation
        // can then remove the head either before or after it is served.
        let mut head = room.take(3);
        let mut next = room.take(3);
        let calls = Arc::new(Calls(AtomicUsize::new(0)));
        let waker = Waker::from(calls.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut head)
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert!(Pin::new(&mut next).poll(&mut cx).is_pending());
        let cancel = thread::spawn(move || drop(head));
        room.give_back_at(0).run();
        cancel.join().unwrap();
        refill.join().unwrap();

        // No settle or wake is still in flight. Never rescue a lost wake by polling.
        assert_eq!(calls.0.load(SeqCst), 1);
        assert_eq!(room.used(), 3);
        assert_eq!(Pin::new(&mut next).poll(&mut cx), Poll::Ready(Ok(())));
        assert!(!room.try_take(1));
        room.give_back(3).run();
        assert_eq!(room.used(), 0);
        assert!(room.try_take(3));
        assert!(!room.try_take(1));
    });
}

#[test]
fn close_tells_the_whole_line_during_refund_and_cancellation() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(2, 2, 2));
        assert!(room.try_take_at(0));
        assert!(room.try_take_at(0));
        let mut cancelled = room.take(2);
        assert!(Pin::new(&mut cancelled)
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        let mut pending = [room.take(2), room.take(1)].map(|mut ticket| {
            let calls = Arc::new(Calls(AtomicUsize::new(0)));
            let waker = Waker::from(calls.clone());
            assert!(Pin::new(&mut ticket)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            (ticket, calls, waker)
        });
        // One unit stays out, so the first surviving ticket cannot be served.
        let other = room.clone();
        let refund = thread::spawn(move || other.give_back_at(1).run());
        let cancel = thread::spawn(move || drop(cancelled));
        room.close().run();
        cancel.join().unwrap();
        refund.join().unwrap();
        for (ticket, calls, waker) in &mut pending {
            assert_eq!(calls.0.load(SeqCst), 1);
            assert_eq!(
                Pin::new(ticket).poll(&mut Context::from_waker(waker)),
                Poll::Ready(Err(NoRoom::Closed))
            );
        }
        assert_eq!(room.used(), 1);
        room.give_back_at(0).run();
        assert_eq!(room.used(), 0);
        assert!(!room.try_take_at(0) && !room.try_take_at(1));
    });
}

fn parked(
    room: &Arc<Room>,
) -> (
    Pin<Box<impl Future<Output = Result<(), NoRoom>> + '_>>,
    Arc<Calls>,
) {
    let calls = Arc::new(Calls(AtomicUsize::new(0)));
    let mut wait = Box::pin(room.model_retry());
    let waker = Waker::from(calls.clone());
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    (wait, calls)
}

#[test]
fn retry_registration_cannot_miss_a_return() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 2, 1));
        assert!(room.try_take_at(0));
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(1).run());
        let calls = Arc::new(Calls(AtomicUsize::new(0)));
        let waker = Waker::from(calls.clone());
        let mut cx = Context::from_waker(&waker);
        let mut wait = std::pin::pin!(room.model_retry());
        let first = wait.as_mut().poll(&mut cx);
        release.join().unwrap();
        assert_eq!(calls.0.load(SeqCst), usize::from(first.is_pending()));
        if first.is_pending() {
            assert_eq!(room.used(), 0);
            assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        } else {
            assert_eq!(first, Poll::Ready(Ok(())));
        }
        assert_eq!(room.used(), 1);
    });
}

#[test]
fn retry_cancel_and_failed_delivery_pass_only_once() {
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("failed delivery")
        }
    }
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take(1));
        let mut first = Box::pin(room.model_retry());
        let waker = Waker::from(Arc::new(Fail));
        assert!(first
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let (_second, a) = parked(&room);
        let (_third, b) = parked(&room);
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        drop(first);
        release.join().unwrap();
        assert_eq!((a.0.load(SeqCst), b.0.load(SeqCst)), (1, 0));
        assert!(room.try_take_at(0));
        assert!(!room.try_take_at(0));
    });
}

#[test]
fn retry_stolen_place_is_rechecked_or_rearmed_at_the_head() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take(1));
        let (mut first, a) = parked(&room);
        let (_second, b) = parked(&room);
        room.give_back_at(0).run();
        assert_eq!(a.0.load(SeqCst), 1);
        assert!(room.try_take_at(0));
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        let waker = Waker::from(a.clone());
        let mut cx = Context::from_waker(&waker);
        let retry = first.as_mut().poll(&mut cx);
        release.join().unwrap();
        if retry.is_pending() {
            assert_eq!((a.0.load(SeqCst), b.0.load(SeqCst)), (2, 0));
            assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        } else {
            assert_eq!(retry, Poll::Ready(Ok(())));
            assert_eq!((a.0.load(SeqCst), b.0.load(SeqCst)), (1, 1));
        }
        assert_eq!(room.used(), 1);
    });
}

#[test]
fn retry_two_returns_never_offer_an_old_free_place_again() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(2, 1, 1));
        assert!(room.try_take(2));
        let (_first, a) = parked(&room);
        let (_second, b) = parked(&room);
        let (_third, c) = parked(&room);
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        room.give_back_at(0).run();
        release.join().unwrap();
        assert_eq!([a, b, c].map(|w| w.0.load(SeqCst)), [1, 1, 0]);
        assert_eq!(room.used(), 0);
        assert!(room.try_take(2));
    });
}

fn queued_grant(room: &Arc<Room>) -> (ritsu_core_loom::room::Take, Arc<Calls>) {
    let mut wait = room.take(1);
    let calls = Arc::new(Calls(AtomicUsize::new(0)));
    let waker = Waker::from(calls.clone());
    assert!(Pin::new(&mut wait)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    (wait, calls)
}

#[test]
fn retry_mixed_returns_and_expiry_race_the_selected_poll() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(2, 1, 1));
        assert!(room.try_take(2));
        let (mut retry, r) = parked(&room);
        let (_first, a) = queued_grant(&room);
        let (second, b) = queued_grant(&room);
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        room.give_back_at(0).run();
        release.join().unwrap();
        assert_eq!(
            (r.0.load(SeqCst), a.0.load(SeqCst), b.0.load(SeqCst)),
            (1, 1, 0)
        );
        assert_eq!(room.used(), 1);
        let expiry = room.model_expiry();
        let expire = thread::spawn(move || expiry.wake());
        let waker = Waker::from(r.clone());
        let mut cx = Context::from_waker(&waker);
        let result = retry.as_mut().poll(&mut cx);
        expire.join().unwrap();
        assert_eq!(room.used(), 2);
        assert_eq!(b.0.load(SeqCst), usize::from(result.is_pending()));
        drop(second);
        if result.is_pending() {
            assert_eq!(r.0.load(SeqCst), 2);
            assert_eq!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        } else {
            assert_eq!(result, Poll::Ready(Ok(())));
        }
        assert_eq!(room.used(), 2);
    });
}

#[test]
fn retry_mixed_stale_expiry_cannot_spend_a_rearmed_offer() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(2, 1, 1));
        assert!(room.try_take(2));
        let (mut retry, calls) = parked(&room);
        let (first, a) = queued_grant(&room);
        let (_second, b) = queued_grant(&room);
        let (_third, c) = queued_grant(&room);
        room.give_back(2).run();
        assert_eq!((a.0.load(SeqCst), calls.0.load(SeqCst)), (1, 1));
        let stale = room.model_expiry();
        assert!(room.try_take(1));
        let waker = Waker::from(calls.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(retry.as_mut().poll(&mut cx).is_pending());
        drop(first);
        assert_eq!(b.0.load(SeqCst), 1);
        let expire = thread::spawn(move || stale.wake());
        room.give_back_at(0).run();
        expire.join().unwrap();
        assert_eq!((calls.0.load(SeqCst), c.0.load(SeqCst)), (2, 0));
        assert_eq!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        assert_eq!(room.used(), 2);
    });
}

#[test]
fn retry_mixed_failed_wake_and_cancel_refund_only_once() {
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("mixed delivery failed")
        }
    }
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take_at(0));
        let mut retry = Box::pin(room.model_retry());
        let waker = Waker::from(Arc::new(Fail));
        assert!(retry
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let (first, a) = queued_grant(&room);
        let (second, b) = queued_grant(&room);
        let (_third, c) = queued_grant(&room);
        room.give_back_at(0).run();
        assert_eq!(a.0.load(SeqCst), 1);
        let release = thread::spawn(move || drop(first));
        drop(retry);
        release.join().unwrap();
        assert_eq!((b.0.load(SeqCst), c.0.load(SeqCst)), (1, 0));
        assert!(!room.try_take_at(0));
        drop(second);
        assert_eq!(c.0.load(SeqCst), 1);
        assert_eq!(room.used(), 1);
    });
}

#[test]
fn retry_close_detaches_the_whole_remaining_line() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take(1));
        let mut waits = [parked(&room), parked(&room)];
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        room.close().run();
        release.join().unwrap();
        for (wait, calls) in &mut waits {
            assert_eq!(calls.0.load(SeqCst), 1);
            assert_eq!(
                wait.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Err(NoRoom::Closed))
            );
        }
        assert_eq!(room.used(), 0);
        assert!(!room.try_take_at(0));
    });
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
