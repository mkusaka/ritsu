//! Targeted stock and cancellation races beyond the generated room histories.
#![cfg(not(miri))]
use loom::{
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    thread,
};
use ritsu_core_loom::room::{NoRoom, Room, Take};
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
    eprintln!("{} complete executions", explore(check));
}

fn explore(check: impl Fn() + Send + Sync + 'static) -> usize {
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
    count.load(SeqCst)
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

fn parked(room: &Arc<Room>) -> (Pin<Box<ritsu_core_loom::room::Take>>, Arc<Calls>) {
    let calls = Arc::new(Calls(AtomicUsize::new(0)));
    let mut wait = Box::pin(room.take(1));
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
        let mut wait = std::pin::pin!(room.take(1));
        let first = wait.as_mut().poll(&mut cx);
        release.join().unwrap();
        assert_eq!(calls.0.load(SeqCst), usize::from(first.is_pending()));
        if first.is_pending() {
            assert_eq!(room.used(), 1);
            assert!(!room.try_take_at(0));
            assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        } else {
            assert_eq!(first, Poll::Ready(Ok(())));
        }
        assert_eq!(room.used(), 1);
    });
}

#[test]
fn retry_cancel_and_failed_delivery_pass_only_once() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take(1));
        let mut first = Box::pin(room.take(1));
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
        assert!(!room.try_take_at(0));
        drop(_second);
        assert_eq!(b.0.load(SeqCst), 1);
        assert!(!room.try_take_at(0));
    });
}

#[test]
fn retry_return_drop_and_immediate_submission_cannot_steal() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take(1));
        let (first, a) = parked(&room);
        let (mut second, b) = parked(&room);
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        let cancel = thread::spawn(move || drop(first));
        assert!(!room.try_take_at(0));
        release.join().unwrap();
        cancel.join().unwrap();
        assert!(a.0.load(SeqCst) <= 1);
        assert_eq!(b.0.load(SeqCst), 1);
        assert!(!room.try_take(1));
        assert_eq!(
            second
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(()))
        );
        assert_eq!(room.used(), 1);
        room.give_back_at(0).run();
        assert!(room.try_take_at(0));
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
        assert_eq!(room.used(), 2);
        assert!(!room.try_take(1));
        drop((_first, _second, _third));
        assert!(room.try_take(2));
    });
}

#[test]
fn retry_mixed_returns_and_immediate_race_the_selected_poll() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(2, 1, 1));
        assert!(room.try_take(2));
        let (mut retry, r) = parked(&room);
        let (first, a) = parked(&room);
        let (_second, b) = parked(&room);
        let other = room.clone();
        let release = thread::spawn(move || other.give_back_at(0).run());
        room.give_back_at(0).run();
        release.join().unwrap();
        assert_eq!(
            (r.0.load(SeqCst), a.0.load(SeqCst), b.0.load(SeqCst)),
            (1, 1, 0)
        );
        assert_eq!(room.used(), 2);
        let other = room.clone();
        let immediate = thread::spawn(move || assert!(!other.try_take_at(0)));
        let waker = Waker::from(r.clone());
        let mut cx = Context::from_waker(&waker);
        assert_eq!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        drop(first);
        immediate.join().unwrap();
        assert_eq!(b.0.load(SeqCst), 1);
        assert_eq!(room.used(), 2);
    });
}

#[test]
fn retry_failed_delivery_races_claim() {
    for n in 2..=3 {
        let runs = explore(move || {
            let room = Arc::new(Room::with_batch(1, 1, 1));
            assert!(room.try_take(1));
            let mut first = room.take(1);
            let waker = Waker::from(Arc::new(ScriptedWake {
                room: room.clone(),
                calls: AtomicUsize::new(0),
                mode: 3,
            }));
            assert!(Pin::new(&mut first)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            let successors: Vec<_> = (1..n).map(|_| parked(&room)).collect();
            let wake = room.give_back_at(0);
            let delivery = thread::spawn(move || wake.run());
            let calls = Arc::new(Calls(AtomicUsize::new(0)));
            let waker = Waker::from(calls.clone());
            let mut cx = Context::from_waker(&waker);
            let result = Pin::new(&mut first).poll(&mut cx);
            delivery.join().unwrap();
            assert!(!room.try_take_at(0));
            for (successor, observer) in successors {
                assert_eq!(observer.0.load(SeqCst), usize::from(result.is_pending()));
                assert_eq!(calls.0.load(SeqCst), 0);
                drop(successor);
            }
            if result.is_pending() {
                assert_eq!(calls.0.load(SeqCst), 1);
                assert_eq!(Pin::new(&mut first).poll(&mut cx), Poll::Ready(Ok(())));
            } else {
                assert_eq!(result, Poll::Ready(Ok(())));
            }
            assert_eq!(room.used(), 1);
            room.give_back_at(0).run();
            assert_eq!(room.used(), 0);
        });
        eprintln!("refund vs claim with {n} waiters: {runs} complete executions");
    }
}

struct ScriptedWake {
    room: Arc<Room>,
    calls: AtomicUsize,
    mode: usize,
}

impl Wake for ScriptedWake {
    fn wake(self: Arc<Self>) {
        let first = self.calls.fetch_add(1, SeqCst) == 0;
        if self.mode & 1 != 0 && self.room.try_take(1) {
            self.room.give_back(1).run();
        }
        if self.mode & 2 != 0 && first {
            panic!("scripted wake failure");
        }
    }
}

struct ReturnOnDrop(Arc<Room>, bool);
impl Wake for ReturnOnDrop {
    fn wake(self: Arc<Self>) {
        panic!("displaced observer was selected");
    }
}
impl Drop for ReturnOnDrop {
    fn drop(&mut self) {
        self.0.give_back(1).run();
        assert!(!self.1, "scripted destructor failure after release");
    }
}

/// Loom gives its threads 32 KiB. With RUST_BACKTRACE=1 the panic hook overflows that when it
/// prints a scripted panic, and the process aborts. So these schedules run in a larger thread.
fn spawn_roomy(run: impl FnOnce() + Send + 'static) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(run)
        .unwrap()
}

fn replacement_schedules(n: usize) {
    let mut runs = 0;
    // For every waiter independently: notify, reenter, panic, or reenter then panic.
    // Withdraw any one successor concurrently (or none), with either destructor outcome.
    for modes in 0..4usize.pow(n as u32) {
        for withdraw in 0..n {
            for drop_panics in [false, true] {
                let run = Arc::new(move || {
                    let room = Arc::new(Room::new(1));
                    assert!(room.try_take(1));
                    let watchers: Vec<_> = (0..n)
                        .map(|i| {
                            Arc::new(ScriptedWake {
                                room: room.clone(),
                                calls: AtomicUsize::new(0),
                                mode: (modes >> (2 * i)) & 3,
                            })
                        })
                        .collect();
                    let mut tickets: Vec<_> = (0..n).map(|_| Some(room.take(1))).collect();
                    let poll = |ticket: &mut Take, waker: &Waker| {
                        Pin::new(ticket).poll(&mut Context::from_waker(waker))
                    };
                    let mut head = tickets[0].take().unwrap();
                    assert!(poll(
                        &mut head,
                        &Arc::new(ReturnOnDrop(room.clone(), drop_panics)).into()
                    )
                    .is_pending());
                    for (ticket, observer) in tickets[1..].iter_mut().zip(&watchers[1..]) {
                        assert!(
                            poll(ticket.as_mut().unwrap(), &observer.clone().into()).is_pending()
                        );
                    }
                    let cancel = tickets[withdraw]
                        .take()
                        .map(|ticket| spawn_roomy(move || drop(ticket)));
                    let result = poll(&mut head, &watchers[0].clone().into());
                    if let Some(cancel) = cancel {
                        cancel.join().unwrap();
                    }
                    if result.is_ready() {
                        assert_eq!(result, Poll::Ready(Ok(())));
                        room.give_back(1).run();
                    } else {
                        assert_ne!(watchers[0].mode & 2, 0, "a successful delivery was lost");
                    }
                    for (i, (ticket, observer)) in tickets.into_iter().zip(&watchers).enumerate() {
                        if let Some(mut ticket) = ticket {
                            // Never rescue an unnotified reservation by polling it.
                            assert_eq!(observer.calls.load(SeqCst), 1);
                            if observer.mode & 2 == 0 {
                                if result.is_pending() {
                                    assert_eq!(watchers[0].calls.load(SeqCst), 1);
                                }
                                for (j, younger) in watchers.iter().enumerate().skip(i + 1) {
                                    if j != withdraw {
                                        assert_eq!(younger.calls.load(SeqCst), 0);
                                    }
                                }
                                assert_eq!(poll(&mut ticket, Waker::noop()), Poll::Ready(Ok(())));
                                assert!(!room.try_take(1));
                                room.give_back(1).run();
                            }
                        }
                    }
                    if result.is_pending() {
                        assert_eq!(
                            watchers[0].calls.load(SeqCst),
                            2,
                            "refunded head lost its binding"
                        );
                        assert_eq!(poll(&mut head, Waker::noop()), Poll::Ready(Ok(())));
                        room.give_back(1).run();
                    } else {
                        assert_eq!(watchers[0].calls.load(SeqCst), 1);
                    }
                    assert_eq!(room.used(), 0);
                    assert!(room.try_take(1));
                    assert!(!room.try_take(1));
                    room.give_back(1).run();
                });
                runs += explore(move || {
                    let run = run.clone();
                    spawn_roomy(move || run()).join().unwrap();
                });
            }
        }
    }
    eprintln!(
        "{n} waiters: {} callback/withdrawal cases, {runs} complete executions",
        2 * n * 4usize.pow(n as u32)
    );
}

#[test]
fn hostile_replacement_two_waiters() {
    replacement_schedules(2);
}

#[test]
fn hostile_replacement_three_waiters() {
    replacement_schedules(3);
}

#[test]
fn a_refunded_poll_rechecks_after_cloning_a_fresh_waker() {
    use std::{
        cell::Cell,
        task::{RawWaker, RawWakerVTable},
    };

    thread_local! {
        static CLOSE_ON_SECOND_CLONE: Cell<Option<(Arc<Room>, bool)>> = const { Cell::new(None) };
    }
    fn clone(_: *const ()) -> RawWaker {
        CLOSE_ON_SECOND_CLONE.with(|hook| match hook.take() {
            Some((room, true)) => room.close().run(),
            Some((room, false)) => hook.set(Some((room, true))),
            None => (),
        });
        raw()
    }
    fn raw() -> RawWaker {
        fn fail(_: *const ()) {
            panic!("refund");
        }
        static OPS: RawWakerVTable = RawWakerVTable::new(clone, fail, fail, |_| {});
        RawWaker::new(std::ptr::null(), &OPS)
    }

    exhaustive(|| {
        let room = Arc::new(Room::new(1));
        assert!(room.try_take(1));
        let mut take = room.take(1);
        let old = Waker::from(Arc::new(ReturnOnDrop(room.clone(), false)));
        assert!(Pin::new(&mut take)
            .poll(&mut Context::from_waker(&old))
            .is_pending());
        drop(old);
        CLOSE_ON_SECOND_CLONE.set(Some((room.clone(), false)));
        // SAFETY: the static vtable ignores the null data and only accesses thread-local state.
        let waker = unsafe { Waker::from_raw(raw()) };
        assert_eq!(
            Pin::new(&mut take).poll(&mut Context::from_waker(&waker)),
            Poll::Ready(Err(NoRoom::Closed))
        );
        assert_eq!(room.used(), 0);
        assert!(!room.try_take(1));
    });
}

struct Fail;
impl Wake for Fail {
    fn wake(self: Arc<Self>) {
        panic!("failed delivery")
    }
}

#[test]
fn retry_mixed_failed_wake_and_cancel_refund_only_once() {
    exhaustive(|| {
        let room = Arc::new(Room::with_batch(1, 1, 1));
        assert!(room.try_take_at(0));
        let (first, a) = parked(&room);
        let mut retry = Box::pin(room.take(1));
        let waker = Waker::from(Arc::new(Fail));
        assert!(retry
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let (second, b) = parked(&room);
        let (_third, c) = parked(&room);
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
        for (index, (wait, calls)) in waits.iter_mut().enumerate() {
            assert_eq!(calls.0.load(SeqCst), 1);
            match wait.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(Ok(())) if index == 0 => room.give_back(1).run(),
                Poll::Ready(Err(NoRoom::Closed)) => (),
                other => panic!("bad close: {other:?}"),
            }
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
