//! Exercise the production CAS loop with Loom atomics.
use loom::sync::{atomic, Arc};
use loom::thread;

#[path = "../../src/uring_state.rs"]
mod state;
use state::Gate;

#[path = "../../src/uring/wake.rs"]
mod wake;

// The mutex represents channel publication; the bit represents an unread
// eventfd count (poll is level triggered). A close must wake even with no job.
fn sleep_race(send: bool, close: bool, check_before_arm: bool) {
    loom::model(move || {
        let sleep = Arc::new(wake::Sleep::default());
        let inbox = Arc::new(loom::sync::Mutex::new((false, false)));
        let publish = |closing: bool| {
            let inbox = inbox.clone();
            let sleep = sleep.clone();
            thread::spawn(move || {
                {
                    let mut queue = inbox.lock().unwrap();
                    if closing {
                        queue.1 = true;
                    } else if !queue.1 {
                        queue.0 = true;
                    } else {
                        return false;
                    }
                }
                sleep.take()
            })
        };
        let sender = send.then(|| publish(false));
        let closer = close.then(|| publish(true));
        let ready = || {
            let closed = inbox.lock().unwrap().1;
            closed || inbox.lock().unwrap().0
        };
        let parked = if check_before_arm {
            let stale = ready();
            sleep.arm(|| stale)
        } else {
            sleep.arm(ready)
        };
        let mut readable = false;
        for job in sender.into_iter().chain(closer) {
            readable |= job.join().unwrap();
        }
        assert!(ready());
        assert!(!parked || readable, "lost inbox wake");
    });
}

#[test]
fn refill_send_close_and_sleep() {
    sleep_race(true, false, false);
    sleep_race(false, true, false);
    sleep_race(true, true, false);
}

#[test]
#[should_panic(expected = "lost inbox wake")]
fn refill_check_before_arm_loses_send() {
    sleep_race(true, false, true);
}

#[test]
fn cancellation_and_dispatch_have_exactly_one_winner() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(!gate.finish());
        let dropper = gate.clone();
        let cancel = thread::spawn(move || dropper.cancel());
        let started = gate.start();
        assert!(gate.finish());
        assert_ne!(started, cancel.join().unwrap());
        assert!(!gate.start());
        assert!(!gate.cancel());
        assert!(!gate.finish());
    });
}

#[test]
fn repeated_cancellation_does_not_reclaim_a_running_buffer() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let observer = gate.clone();
        let canceller = thread::spawn(move || {
            let first = observer.cancel();
            assert!(!observer.cancel());
            first
        });
        let started = gate.start();
        assert_ne!(started, canceller.join().unwrap());
        assert!(gate.finish());
        assert!(!gate.finish());
    });
}

#[test]
fn loss_seals_the_gate_before_or_after_cancel() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let observer = gate.clone();
        let canceller = thread::spawn(move || observer.cancel());
        assert!(gate.lose());
        canceller.join().unwrap();
        assert!(!gate.cancel());
        assert!(!gate.start());
        assert!(!gate.finish());
        assert!(!gate.lose());
    });
}

#[test]
fn running_can_finish_or_be_lost_but_never_both() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(gate.start());
        let observer = gate.clone();
        let loss = thread::spawn(move || observer.lose());
        let finished = gate.finish();
        assert_ne!(finished, loss.join().unwrap());
        assert!(!gate.cancel());
        assert!(!gate.start());
    });
}

#[allow(dead_code)]
#[path = "../../src/ring_steps.rs"]
mod ring_steps;
use ring_steps::{
    advance_marker, after_drain, backup_step, can_fence, claim_completion, consumed_prefix,
    data_index, data_tag, replacement_due, withdraw, witnessed, Marker,
};
macro_rules! items { ($($i:item)*) => { $($i)* }; }
#[test]
fn completion_exclusively_reclaims_started_buffer() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(gate.start());
        let observer = gate.clone();
        let cancel = thread::spawn(move || observer.cancel());
        let mut flight = Some(Box::new(17u8));
        assert!(claim_completion(&mut flight, 1, 2).is_none());
        let owned = claim_completion(&mut flight, 1, 1).unwrap();
        assert!(gate.finish());
        assert!(!cancel.join().unwrap());
        assert!(claim_completion(&mut flight, 1, 1).is_none());
        assert_eq!(*owned, 17);
    });
}

#[test]
fn frozen_submission_boundary_racing_loss_and_final_cqe() {
    for pending in 0..=3 {
        loom::model(move || {
            let k = consumed_prefix(2, pending);
            let gate = Arc::new(Gate::new());
            assert!(gate.start());
            let peer = gate.clone();
            let loss = thread::spawn(move || peer.lose());
            let mut slot = Some(Box::new(5));
            let early = withdraw(&mut slot, 1, k);
            assert_eq!(early.is_some(), pending == 1 || pending == 2);
            let finished = gate.finish();
            let late = claim_completion(&mut slot, 1, 1);
            assert_ne!(early.is_some(), late.is_some());
            assert_ne!(loss.join().unwrap(), finished);
            assert_eq!(*early.or(late).unwrap(), 5);
        });
    }
}

#[test]
fn observer_loss_does_not_grant_drain_permission() {
    for pending in 0..=1 {
        loom::model(move || {
            let gate = Arc::new(Gate::new());
            assert!(gate.start());
            let other = gate.clone();
            let observer = thread::spawn(move || other.lose());
            let armed = can_fence(2, consumed_prefix(2, pending), pending);
            let mut slot = Some(Box::new(11));
            assert!(after_drain(&mut slot, witnessed(armed, u64::MAX, -1)).is_none());
            let terminal = gate.finish();
            let drain = after_drain(&mut slot, witnessed(armed, u64::MAX, 0));
            let data = claim_completion(&mut slot, 0, 0);
            assert_ne!(observer.join().unwrap(), terminal);
            assert_eq!(drain.is_some(), pending == 0);
            assert_ne!(drain.is_some(), data.is_some());
        });
    }
}

#[test]
fn reply_retirement_does_not_return_the_storage_permit() {
    use atomic::{AtomicBool, Ordering};
    struct Lease(Arc<AtomicBool>);
    impl Drop for Lease {
        fn drop(&mut self) {
            assert!(!self.0.swap(true, Ordering::Release));
        }
    }
    for marker in [true, false] {
        loom::model(move || {
            let available = Arc::new(AtomicBool::new(false));
            let gate = Arc::new(Gate::new());
            let mut flight = Some(Lease(available.clone()));
            assert!(gate.start());
            let peer = gate.clone();
            let observer = thread::spawn(move || peer.lose());
            assert!(!available.load(Ordering::Acquire));
            let won = gate.finish();
            assert!(claim_completion(&mut flight, 1, 2).is_none());
            assert!(!available.load(Ordering::Acquire));
            let confirmed = witnessed(marker, u64::MAX, 0);
            let retired =
                after_drain(&mut flight, confirmed).or_else(|| claim_completion(&mut flight, 1, 1));
            assert!(retired.is_some());
            assert!(!available.load(Ordering::Acquire));
            drop(retired);
            assert_ne!(observer.join().unwrap(), won);
            assert!(available.load(Ordering::Acquire));
            assert!(flight.is_none());
        });
    }
}

#[test]
fn slot_reuse_requires_the_current_generation() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(gate.start());
        let peer = gate.clone();
        let loss = thread::spawn(move || peer.lose());
        let current = data_tag(2, 15).unwrap();
        let stale = data_tag(1, 15).unwrap();
        assert_eq!(data_index(current), data_index(stale));
        let mut slot = Some(9);
        assert_eq!(claim_completion(&mut slot, current, stale), None);
        assert_ne!(gate.finish(), loss.join().unwrap());
        assert_eq!(claim_completion(&mut slot, current, current), Some(9));
    });
}

#[path = "../../src/batch_steps.rs"]
mod batch_steps;
use batch_steps::detach_batch;
use std::collections::VecDeque;
#[test]
fn drain_swap_and_concurrent_admission_preserve_fifo() {
    loom::model(|| {
        let queue = Arc::new(loom::sync::Mutex::new(VecDeque::from([1])));
        let producer = queue.clone();
        let publish = thread::spawn(move || producer.lock().unwrap().push_back(2));
        let mut current = VecDeque::new();
        assert!(detach_batch(&mut queue.lock().unwrap(), &mut current));
        publish.join().unwrap();
        assert!(!detach_batch(&mut queue.lock().unwrap(), &mut current));
        let mut drained = current.drain(..).collect::<Vec<_>>();
        if detach_batch(&mut queue.lock().unwrap(), &mut current) {
            drained.extend(current);
        }
        assert_eq!(drained, [1, 2]);
    });
}

#[test]
fn retrying_the_same_marker_cannot_retire_before_consumption() {
    loom::model(|| {
        let owner = Arc::new(loom::sync::Mutex::new(Some(41)));
        let late = owner.clone();
        let cqe = thread::spawn(move || claim_completion(&mut late.lock().unwrap(), 7, 7));
        let mut state = Marker::Queued;
        for pending in [1, 1, 0] {
            state = advance_marker(state, 1, || pending);
            let confirmed = witnessed(matches!(state, Marker::Armed), u64::MAX, 0);
            let lease = after_drain(&mut owner.lock().unwrap(), confirmed);
            if pending == 1 {
                assert!(lease.is_none());
            } else {
                assert_eq!(
                    usize::from(lease.is_some()) + usize::from(cqe.join().unwrap().is_some()),
                    1
                );
                return;
            }
        }
    });
}

// Model the lazy event and listener list as separate linearization
// points. Waiting after a terminal report must already have a wake.
include!("../../src/report_steps.rs");
report_steps!(items);
count_steps!(items);
fn retirement_monitor(recheck: bool) {
    use loom::sync::Mutex;
    loom::model(move || {
        let status = Arc::new(Mutex::new(outstanding(&[Some(())])));
        let event = Arc::new(Mutex::new(None::<Arc<Mutex<Option<bool>>>>));
        let report = status.clone();
        let watcher = event.clone();
        let owner = thread::spawn(move || {
            *report.lock().unwrap() = outstanding(&[None::<()>]);
            if let Some(queue) = watcher.lock().unwrap().as_ref() {
                let mut list = queue.lock().unwrap();
                if list.is_some() {
                    *list = Some(true);
                }
            }
        });
        let pending = *status.lock().unwrap() != 0;
        if pending {
            let queue = Arc::new(Mutex::new(None));
            *event.lock().unwrap() = Some(queue.clone());
            *queue.lock().unwrap() = Some(false);
            let wait = !recheck || pending_report(*status.lock().unwrap(), ()).is_some();
            owner.join().unwrap();
            assert!(
                !wait || *queue.lock().unwrap() == Some(true),
                "lost retirement"
            );
        } else {
            owner.join().unwrap();
        }
    })
}

#[test]
fn lazy_registration_observes_terminal_report() {
    retirement_monitor(true)
}
#[test]
#[should_panic(expected = "lost retirement")]
fn unchecked_registration_can_miss_terminal_report() {
    retirement_monitor(false)
}

#[path = "../../src/stall_steps.rs"]
mod stall_steps;
use stall_steps::{reset_after_progress, stall_remaining};

#[test]
fn stalled_wait_does_not_retire_consumed_storage() {
    loom::model(|| {
        let slot = Arc::new(loom::sync::Mutex::new(Some(9usize)));
        let local = slot.clone();
        let late = thread::spawn(move || claim_completion(&mut local.lock().unwrap(), 7, 7));
        assert_eq!(stall_remaining(10, 7), Some(3));
        assert!(!reset_after_progress(1, 1));
        assert_eq!(stall_remaining(10, 10), None);
        assert_eq!(withdraw(&mut slot.lock().unwrap(), 0, 1), None);
        assert_eq!(late.join().unwrap(), Some(9));
        assert!(slot.lock().unwrap().is_none());
    });
}

partition_steps!(items);

#[test]
fn snapshot_never_counts_a_drained_slot_twice() {
    use loom::sync::Mutex;
    loom::model(|| {
        // One withdrawn tail, one observed CQE and a final missing CQE.
        let state = Arc::new(Mutex::new((1usize, 0usize)));
        let owner = state.clone();
        let reaper = thread::spawn(move || *owner.lock().unwrap() = (0, 1));
        let snapshot = || {
            let (pending, drained) = *state.lock().unwrap();
            partition(3, 2, pending, drained)
        };
        let done = Some((1, 1, 1));
        let observed = snapshot();
        assert!(observed.is_none() || observed == done);
        reaper.join().unwrap();
        assert_eq!(snapshot(), done);
    });
}

include!("../../src/freeze_steps.rs");
freeze_steps!(items);

#[test]
fn queue_loss_is_visible_before_inline_reaping() {
    use atomic::{AtomicBool, Ordering};
    struct Credit(Arc<AtomicBool>);
    impl Drop for Credit {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    loom::model(|| {
        let rejected = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        let queued = Credit(rejected.clone());
        let flight = Credit(released.clone());
        let published = Arc::new(AtomicBool::new(false));
        let snapshot = published.clone();
        let owner = thread::spawn(move || {
            let pending = freeze(queued, flight);
            snapshot.store(true, Ordering::Release);
            drop(pending);
        });
        // Model the release/acquire edge of the recovery snapshot lock.
        if published.load(Ordering::Acquire) {
            assert!(rejected.load(Ordering::Relaxed));
        }
        owner.join().unwrap();
        assert!(rejected.load(Ordering::Relaxed));
        assert!(released.load(Ordering::Relaxed));
    });
}

#[allow(dead_code)]
#[path = "../../src/channel_steps.rs"]
mod channel_steps;
mod reaper_queue {
    use super::channel_steps::{commit, consume, seal, TrySendError};
    use super::{thread, Arc};
    use loom::sync::Mutex;
    use std::collections::VecDeque;
    include!("../../src/reaper_steps.rs");
    reaper_steps!(items);

    #[test]
    fn closing_before_send_and_draining_after_commit_are_exclusive() {
        loom::model(|| {
            let shared = Arc::new(Mutex::new((VecDeque::new(), false)));
            let receiver = shared.clone();
            let worker = thread::spawn(move || {
                let mut inbox = receiver.lock().unwrap();
                let (queue, closed) = &mut *inbox;
                assert!(seal(closed));
                consume(queue, *closed).ok()
            });
            let backup = {
                let mut inbox = shared.lock().unwrap();
                let (queue, closed) = &mut *inbox;
                fallback(commit(queue, *closed, 1, Box::new(42)))
            };
            let remote = worker.join().unwrap();
            assert_ne!(backup.is_some(), remote.is_some());
            assert_eq!(*backup.or(remote).unwrap(), 42);
            assert!(shared.lock().unwrap().0.is_empty());
        });
    }
}

#[test]
fn redundant_markers_compete_with_the_late_data_completion() {
    loom::model(|| {
        let payload = Arc::new(loom::sync::Mutex::new(Some(Box::new(73))));
        let peer = payload.clone();
        let data = thread::spawn(move || claim_completion(&mut peer.lock().unwrap(), 7, 7));
        let mut scans = 5;
        assert!(!replacement_due(false, &mut scans));
        for _ in 0..4 {
            assert!(!replacement_due(true, &mut scans));
        }
        let queued = backup_step(Marker::Armed, Marker::Absent, &mut scans, |prior| {
            assert_eq!(prior, Marker::Absent);
            Marker::Queued
        });
        let entered = backup_step(Marker::Armed, queued, &mut scans, |prior| {
            assert_eq!(prior, Marker::Queued);
            Marker::Armed
        });
        assert_eq!(
            backup_step(Marker::Armed, entered, &mut scans, |_| panic!(
                "duplicate NOP"
            )),
            Marker::Armed
        );
        let mut retired = Vec::new();
        for rc in [-1, 0, 0] {
            let success = witnessed(true, u64::MAX, rc);
            retired.extend(after_drain(&mut payload.lock().unwrap(), success));
        }
        retired.extend(data.join().unwrap());
        assert_eq!(retired.len(), 1);
        assert_eq!(*retired[0], 73);
    });
}

include!("../../src/scan_steps.rs");
scan_steps!(items);

#[test]
fn status_reader_sees_backup_and_scan_count_together() {
    loom::model(|| {
        let status = Arc::new(loom::sync::Mutex::new((0u64, false)));
        let report = status.clone();
        let worker = thread::spawn(move || {
            for observed in [None, Some(true), Some(false)] {
                let mut snapshot = report.lock().unwrap();
                *snapshot = next_scan(snapshot.0, snapshot.1, observed);
            }
        });
        let (count, queued) = *status.lock().unwrap();
        assert_eq!(queued, count > 0);
        assert!(count <= 2);
        worker.join().unwrap();
        assert_eq!(*status.lock().unwrap(), (2, true));
    });
}

include!("../../src/exit_steps.rs");
macro_rules! exit_items {
    ($item:item) => {
        $item
    };
}
exit_steps!(exit_items);

#[test]
fn owner_exit_detaches_or_bypasses_waiter_before_retirement() {
    loom::model(|| {
        let state = Arc::new(loom::sync::Mutex::new((None, None)));
        let publisher = state.clone();
        let owner = thread::spawn(move || {
            let mut state = publisher.lock().unwrap();
            let (result, waiting) = &mut *state;
            exit_signal(result, waiting, 7)
        });
        let observed = {
            let mut state = state.lock().unwrap();
            if state.0.is_none() {
                state.1 = Some(13);
            }
            state.0
        };
        let notification = owner.join().unwrap();
        assert!(matches!(
            (observed, notification),
            (None, Some(13)) | (Some(7), None)
        ));
        let mut state = state.lock().unwrap();
        let (result, waiting) = &mut *state;
        assert_eq!(exit_signal(result, waiting, 8), None);
        assert_eq!((*result, *waiting), (Some(7), None));
    });
}

self_wait_steps!(exit_items);

#[test]
fn reaper_callback_rejects_only_its_own_live_wait() {
    loom::model(|| {
        let status = Arc::new(loom::sync::Mutex::new((None, 1usize)));
        let check = |state: &(Option<thread::ThreadId>, usize)| {
            self_wait(false, state.0 == Some(thread::current().id()), state.1)
        };
        let recovery = status.clone();
        let worker = thread::spawn(move || {
            recovery.lock().unwrap().0 = Some(thread::current().id());
            assert!(check(&recovery.lock().unwrap()));
            recovery.lock().unwrap().1 = 0;
            assert!(!check(&recovery.lock().unwrap()));
        });
        assert!(!check(&status.lock().unwrap()));
        worker.join().unwrap();
        assert_eq!(status.lock().unwrap().1, 0);
        assert!(self_wait(true, false, 0));
    });
}

#[path = "../../src/ring_budget_steps.rs"]
mod ring_budget_steps;
use ring_budget_steps::{refund_slots, settle_charge, take_slots};

#[test]
fn replacement_capacity_requires_exit_and_terminal_retirement() {
    use loom::sync::Mutex;
    loom::model(|| {
        let free = Arc::new(Mutex::new(3usize));
        assert!(ring_budget_steps::valid_depth(3));
        assert!(take_slots(&mut free.lock().unwrap(), 3));
        let state = Arc::new(Mutex::new((Some(3usize), false, 1usize)));
        let mut jobs = Vec::new();
        for exits in [true, false] {
            let free = free.clone();
            let state = state.clone();
            jobs.push(thread::spawn(move || {
                let mut s = state.lock().unwrap();
                if exits {
                    s.1 = true;
                } else {
                    s.2 = 0;
                }
                let (charge, exited, pending) = &mut *s;
                let _ = settle_charge(charge, *exited, Some(*pending), |n| {
                    refund_slots(&mut free.lock().unwrap(), n);
                });
            }));
        }
        let admitted = take_slots(&mut free.lock().unwrap(), 2);
        if admitted {
            assert_eq!(*state.lock().unwrap(), (None, true, 0));
        }
        for job in jobs {
            job.join().unwrap();
        }
        assert_eq!(*free.lock().unwrap(), if admitted { 1 } else { 3 });
    });
}

#[test]
fn enter_only_for_the_sole_unconsumed_marker() {
    for (marker, depth, expected) in [
        (Marker::Absent, 1, Marker::Absent),
        (Marker::Armed, 1, Marker::Armed),
        (Marker::Queued, 2, Marker::Absent),
        (Marker::Queued, 0, Marker::Armed),
    ] {
        assert_eq!(
            advance_marker(marker, depth, || panic!("unexpected enter")),
            expected
        );
    }
}

fn competing_replacements(replay_charge: bool) {
    use loom::sync::Mutex;

    loom::model(move || {
        // One unrelated slot stays reserved throughout the whole schedule.
        let free = Arc::new(Mutex::new(3usize));
        assert!(take_slots(&mut free.lock().unwrap(), 3));
        let progress = Arc::new(Mutex::new((Some(3usize), false, 1usize)));
        let exiting = progress.clone();
        let pool = free.clone();
        let owner = thread::spawn(move || {
            let mut slot = exiting.lock().unwrap();
            let (charge, exited, pending) = &mut *slot;
            *exited = true;
            let _ = settle_charge(charge, *exited, Some(*pending), |n| {
                refund_slots(&mut pool.lock().unwrap(), n);
            });
        });
        let pool = free.clone();
        let opener = thread::spawn(move || take_slots(&mut pool.lock().unwrap(), 3));

        // Retire first, then attempt replacement outside the progress lock.
        // A late owner exit may race both the callback and the other opener.
        let report = || {
            let mut slot = progress.lock().unwrap();
            let (charge, exited, pending) = &mut *slot;
            *pending = outstanding(&[None::<()>]);
            let _ = settle_charge(charge, *exited, Some(*pending), |n| {
                refund_slots(&mut free.lock().unwrap(), n);
            });
        };
        report();
        let callback = take_slots(&mut free.lock().unwrap(), 3);
        if callback {
            assert_eq!(*progress.lock().unwrap(), (None, true, 0));
        }
        owner.join().unwrap();
        let other = opener.join().unwrap();
        assert!(!(callback && other));
        if replay_charge {
            progress.lock().unwrap().0 = Some(3);
        }
        report();
        assert_eq!(*progress.lock().unwrap(), (None, true, 0));
        let remaining = *free.lock().unwrap();
        assert_eq!(
            remaining + 3 * usize::from(callback || other) + 1,
            4,
            "replayed retirement credit"
        );
    });
}

#[test]
fn retirement_callback_and_opener_cannot_both_reuse_the_charge() {
    competing_replacements(false);
}

#[test]
#[should_panic(expected = "replayed retirement credit")]
fn replayed_charge_is_observable_after_either_admission() {
    competing_replacements(true);
}
