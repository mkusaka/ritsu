//! One shared control allocation with the production operations under Loom.
use loom::sync::{Arc, Mutex};
use loom::thread;
#[allow(dead_code)]
#[path = "../../../verus-async/src/join.rs"]
mod join;
use join::*;
include!("../../../verus-async/src/remote.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
remote_steps!(items);

#[test]
fn cancellation_and_rearming_cannot_lose_both_wakers() {
    loom::model(|| {
        let cell = Arc::new(Mutex::new(Some(Some(1u8))));
        let writer = cell.clone();
        let child = thread::spawn(move || arm(&mut writer.lock().unwrap(), 2));
        let selected = disarm(&mut cell.lock().unwrap());
        let (run, retired) = child.join().unwrap();
        assert_eq!(
            (selected, retired),
            if run {
                (Some(2), Some(1))
            } else {
                (Some(1), Some(2))
            }
        );
        assert!(disarm(&mut cell.lock().unwrap()).is_none());
    })
}

#[test]
fn completion_and_withdrawal_destroy_exactly_one_result() {
    loom::model(|| {
        let pair = Arc::new(Mutex::new((
            Some(Some(1u8)),
            Slot::<usize, u8>::Waiting(Some(2)),
        )));
        let owner = pair.clone();
        let child = thread::spawn(move || {
            let (worker, slot) = &mut *owner.lock().unwrap();
            resolve_pair(worker, slot, 42)
        });
        let (wake, removed) = {
            let (worker, slot) = &mut *pair.lock().unwrap();
            withdraw_pair(worker, slot)
        };
        let (retired, published) = child.join().unwrap();
        match removed {
            Slot::Finished(42) => {
                assert_eq!((wake, retired, published), (None, Some(1), Ok(Some(2))))
            }
            Slot::Waiting(Some(2)) => {
                assert_eq!((wake, retired, published), (Some(1), None, Err(42)))
            }
            _ => panic!("invalid withdrawal"),
        }
        assert!(matches!(pair.lock().unwrap().1, Slot::Taken));
    })
}

use loom::sync::atomic::{fence, AtomicBool, AtomicUsize, Ordering};
include!("../../src/runtime/return_steps.rs");
return_steps!(items);
include!("../../src/runtime/returns.rs");

#[test]
fn saturated_thief_observes_return_or_receives_rescan() {
    loom::model(|| {
        let returns = Arc::new(Returns::default());
        let publisher = returns.clone();
        let owner = thread::spawn(move || publisher.publish());
        let mut live = 1;
        let scan = returns.can_scan(&mut live, 1);
        let wake = owner.join().unwrap();
        assert!(scan || wake);
        returns.drain(&mut live);
        assert_eq!(live, 0);
    })
}

// The first scan finds one credit, cancels its registration and admits a
// job. If the second scan parks, the other publisher must ask for a wake.
#[test]
fn cancelled_registration_keeps_later_credit_visible() {
    let mut model = loom::model::Builder::new();
    // Enough to find the lost wake if the cancellation is a plain store.
    model.preemption_bound = Some(2);
    model.check(|| {
        let returns = Arc::new(Returns::default());
        let (a, b) = (returns.clone(), returns.clone());
        let first = thread::spawn(move || a.publish());
        let second = thread::spawn(move || b.publish());
        let mut live = 2;
        let scan = returns.can_scan(&mut live, 2);
        // The first wake is consumed before the second scan.
        first.join().unwrap();
        if scan && live == 1 {
            live = 2;
            let again = returns.can_scan(&mut live, 2);
            assert!(second.join().unwrap() || again, "stranded credit");
        } else {
            second.join().unwrap();
        }
    })
}

#[test]
fn two_returns_racing_admission_preserve_exact_count() {
    loom::model(|| {
        let returns = Arc::new(Returns::default());
        let a = returns.clone();
        let b = returns.clone();
        let first = thread::spawn(move || a.publish());
        let second = thread::spawn(move || b.publish());
        let mut live = 2;
        returns.drain(&mut live);
        let admitted = live < 2;
        if admitted {
            admit_live(&mut live);
        }
        assert!(!first.join().unwrap());
        assert!(!second.join().unwrap());
        returns.drain(&mut live);
        assert_eq!(live, usize::from(admitted));
    })
}

include!("../../src/runtime/reply/inline_steps.rs");
inline_steps!(items);
use std::task::Poll;
include!("../../src/runtime/reply/poll_steps.rs");
poll_steps!(items);

#[test]
fn pending_then_terminal_consumes_body_and_credit_once() {
    struct Probe(Arc<AtomicUsize>);
    impl Drop for Probe {
        fn drop(&mut self) {
            assert_eq!(self.0.fetch_add(1, Ordering::SeqCst), 0);
        }
    }
    loom::model(|| {
        let drops = Arc::new(AtomicUsize::new(0));
        let allocation = Arc::new((
            Mutex::new(Some(Probe(drops.clone()))),
            Mutex::new((Some(None::<u8>), Slot::<Option<usize>, u8>::Waiting(None))),
        ));
        let owner = allocation.clone();
        let child = thread::spawn(move || {
            let mut credit = Some(());
            let (run, _) = arm(&mut owner.1.lock().unwrap().0, 1);
            if run {
                assert_eq!(
                    settle_poll(&mut credit, Some(Ok(Poll::<usize>::Pending)), ()),
                    None
                );
                assert!(credit.is_some());
                assert!(owner.0.lock().unwrap().is_some());
            }
            let (poll, _) = arm(&mut owner.1.lock().unwrap().0, 2);
            let ((), result) =
                settle_poll(&mut credit, poll.then_some(Ok(Poll::Ready(42))), ()).unwrap();
            let result = result.ok();
            assert!(credit.is_none());
            drop(owner.0.lock().unwrap().take());
            let (worker, slot) = &mut *owner.1.lock().unwrap();
            resolve_pair(worker, slot, result).1
        });
        let removed = {
            let (worker, slot) = &mut *allocation.1.lock().unwrap();
            withdraw_pair(worker, slot).1
        };
        match (removed, child.join().unwrap()) {
            (Slot::Finished(Some(42)), Ok(None)) | (Slot::Waiting(None), Err(None | Some(42))) => {}
            _ => panic!("missing or duplicate reply"),
        }
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert!(allocation.0.lock().unwrap().is_none());
    });
}

include!("../../src/runtime/cleanup_steps.rs");
cleanup_steps!(items);

#[test]
fn failed_cleanup_displaces_the_output_even_if_observer_withdraws() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Slot::<Result<u8, ()>, u8>::Waiting(Some(1))));
        let producer = slot.clone();
        let owner = thread::spawn(move || {
            let (result, rejected) = after_cleanup(Ok(42), Err(()), false);
            let outcome = finish(&mut producer.lock().unwrap(), result);
            assert_eq!(rejected, Some(Ok(42)));
            outcome
        });
        let taken = withdraw(&mut slot.lock().unwrap());
        match (taken, owner.join().unwrap()) {
            (Slot::Waiting(Some(1)), Err(Err(()))) | (Slot::Finished(Err(())), Ok(Some(1))) => {}
            _ => panic!("invalid cancellation or duplicate publication"),
        }
        assert!(matches!(*slot.lock().unwrap(), Slot::Taken));
    })
}

#[test]
fn repeated_return_or_rescan_reuses_the_same_gate() {
    loom::model(|| {
        let returns = Arc::new(Returns::default());
        for _ in 0..2 {
            let source = returns.clone();
            let publisher = thread::spawn(move || source.publish());
            let mut live = 1;
            let scan = returns.can_scan(&mut live, 1);
            let notified = publisher.join().unwrap();
            if !scan {
                assert!(notified);
                assert!(returns.can_scan(&mut live, 1));
            }
            assert_eq!(live, 0);
            assert_eq!(returns.pending.load(Ordering::Acquire), 0);
        }
    });
}

#[test]
fn transfer_racing_both_shards_returns_the_moved_credit_only_to_destination() {
    loom::model(|| {
        let source = Arc::new(Returns::default());
        let destination = Arc::new(Returns::default());
        let a = source.clone();
        let b = destination.clone();
        let prior = thread::spawn(move || {
            assert!(!a.publish());
            assert!(!b.publish());
        });
        // One queued movable reservation and one outstanding return
        // at the source, plus one outstanding return at the destination.
        let (mut src, mut dst) = (2, 1);
        destination.drain(&mut dst);
        assert!(dst < 2);
        transfer_live(&mut src, &mut dst);
        assert!(!destination.publish());
        destination.drain(&mut dst);
        prior.join().unwrap();
        source.drain(&mut src);
        destination.drain(&mut dst);
        assert_eq!((src, dst), (0, 0));
    });
}

reclaim_steps!(items);

#[test]
fn rejected_future_is_never_moved_after_registration() {
    for started in [false, true] {
        loom::model(move || {
            let control = Arc::new(Mutex::new(Some(None)));
            let mut body = Some(Box::new(13));
            if started {
                assert!(arm(&mut control.lock().unwrap(), 9u8).0);
            }
            let observer = control.clone();
            let cancellation = thread::spawn(move || disarm(&mut observer.lock().unwrap()));
            let fresh = never_started(&control.lock().unwrap());
            let returned = reclaim_body(fresh, &mut body);
            assert_eq!(cancellation.join().unwrap().is_some(), started);
            assert!(!started || returned.is_none());
            assert_ne!(returned.is_some(), body.is_some());
            assert_eq!(*returned.or(body).unwrap(), 13);
        });
    }
}

// An already-running poll can return Ready despite a racing request.
// Its released credit can be reissued before resolving the old receipt.
#[test]
fn returning_before_resolution_preserves_the_refilled_credit_and_worker() {
    loom::model(|| {
        let pair = Arc::new(Mutex::new((
            Some(Some(1u8)),
            Slot::<usize, u8>::Waiting(Some(2)),
        )));
        let returns = Arc::new(Returns::default());
        let publisher = returns.clone();
        let owner = pair.clone();
        let child = thread::spawn(move || {
            let requested = publisher.publish();
            let (worker, slot) = &mut *owner.lock().unwrap();
            (requested, resolve_pair(worker, slot, 42))
        });

        let mut live = 1;
        let mut replacement = Some(None);
        let refilled = returns.can_scan(&mut live, 1);
        if refilled {
            admit_live(&mut live);
            assert_eq!(arm(&mut replacement, 3), (true, None));
        }
        let wake = disarm(&mut pair.lock().unwrap().0);
        let (requested, (retired, published)) = child.join().unwrap();
        assert!(refilled || requested);
        assert!(matches!((wake, retired), (Some(1), None) | (None, Some(1))));
        assert_eq!(published, Ok(Some(2)));
        returns.drain(&mut live);
        assert_eq!(live, usize::from(refilled));
        if !refilled {
            admit_live(&mut live);
            assert_eq!(arm(&mut replacement, 3), (true, None));
        }

        let (worker, result) = &mut *pair.lock().unwrap();
        assert!(disarm(worker).is_none());
        assert!(matches!(observe(result, None).0, Slot::Finished(42)));
        assert!(matches!(observe(result, None).0, Slot::Taken));
        assert_eq!(disarm(&mut replacement), Some(3));
        returns.drain(&mut live);
        assert_eq!(live, 1);
    });
}

#[path = "../../src/runtime/vacancy.rs"]
mod vacancy;

// Callbacks in this model always return normally. Propagate Loom failures.
fn isolated<T>(f: impl FnOnce() -> T) -> Result<T, ()> {
    Ok(f())
}

#[test]
fn a_return_burst_cannot_miss_both_registration_and_drain() {
    #[derive(Default)]
    struct Observer(std::sync::atomic::AtomicUsize);

    impl std::task::Wake for Observer {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    for pinned in [false, true] {
        loom::model(move || {
            let global = Arc::new(vacancy::Vacancy::default());
            let local = Arc::new(vacancy::Vacancy::default());
            let line = (if pinned { &local } else { &global }).clone();
            let mut ticket = vacancy::Ticket::new(line.clone());
            let returns = Arc::new(Returns::default());
            let publisher = returns.clone();
            let writer = thread::spawn(move || {
                for _ in 0..2 {
                    assert!(!publisher.publish());
                    global.released();
                    local.offered();
                }
            });
            let parent = std::sync::Arc::<Observer>::default();
            ticket.register(std::task::Waker::from(parent.clone()));
            let mut live = 2;
            returns.drain(&mut live);
            writer.join().unwrap();
            let delivered = parent.0.load(Ordering::Relaxed);
            assert!(live < 2 || delivered == 1);
            assert!(delivered <= 1);
            returns.drain(&mut live);
            assert_eq!(live, 0);
            line.closed();
            drop(ticket);
            assert_eq!(parent.0.load(Ordering::Relaxed), 1);
            assert_eq!(std::sync::Arc::strong_count(&parent), 1);
        });
    }
}

#[test]
fn reversing_transfers_preserve_both_parked_obligations() {
    loom::model(|| {
        let left = Arc::new(Returns::default());
        let right = Arc::new(Returns::default());
        let (mut a, mut b) = (3, 3);
        assert!(!left.can_scan(&mut a, 3));
        assert!(!right.can_scan(&mut b, 3));

        // Both lanes own a queued packet and a prior completion.
        // The remaining left job survives. Its right peer frees a seat.
        let l = left.clone();
        let r = right.clone();
        let prior = thread::spawn(move || (l.publish(), r.publish()));
        let first = right.publish();
        right.drain(&mut b);
        assert!(b < 3);
        transfer_live(&mut a, &mut b);
        left.drain(&mut a);
        assert!(a < 3);
        transfer_live(&mut b, &mut a);

        // Each moved job publishes only on its destination. Between
        // re-arms exactly one completion consumes each original flag.
        let moved_right = right.publish();
        let moved_left = left.publish();
        let (old_left, old_right) = prior.join().unwrap();
        assert_ne!(moved_left, old_left);
        assert_ne!(first, old_right);
        assert!(!moved_right);
        left.drain(&mut a);
        right.drain(&mut b);
        assert_eq!((a, b), (1, 0));
    });
}

#[test]
fn a_saturated_waiter_is_selected_once_by_return_refill_or_close() {
    loom::model(|| {
        let returns = Arc::new(Returns::default());
        let mut initial = 1;
        assert!(!returns.can_scan(&mut initial, 1));
        let inbox = Arc::new(Mutex::new((initial, false, Some(19u8))));
        let owner = inbox.clone();
        let publisher = returns.clone();
        let release = thread::spawn(move || {
            assert!(publisher.publish());
            owner.lock().unwrap().2.take()
        });
        let lane = inbox.clone();
        let credit = returns.clone();
        let refill = thread::spawn(move || {
            let (live, closed, waiter) = &mut *lane.lock().unwrap();
            if *closed {
                return (false, None);
            }
            credit.drain(live);
            if *live == 1 {
                return (false, None);
            }
            admit_live(live);
            (true, waiter.take())
        });
        let stop = {
            let mut guard = inbox.lock().unwrap();
            guard.1 = true;
            guard.2.take()
        };
        let paid = release.join().unwrap();
        let (admitted, offered) = refill.join().unwrap();
        let mut selected = [stop, paid, offered].into_iter().flatten();
        assert_eq!(selected.next(), Some(19));
        assert_eq!(selected.next(), None);
        let (live, closed, waiter) = &mut *inbox.lock().unwrap();
        returns.drain(live);
        assert!(*closed && waiter.is_none());
        assert_eq!(*live, usize::from(admitted));
        if admitted {
            assert!(!returns.publish());
            returns.drain(live);
        }
        assert_eq!(*live, 0);
    });
}
