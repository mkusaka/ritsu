//! The worker lease and the full admission deque with Loom atomics.
#![allow(dead_code)]
use loom::sync;
#[path = "../../src/marks.rs"]
mod marks;
use loom::sync::atomic;
#[allow(dead_code)]
#[path = "../../../verus-async/src/join.rs"]
mod join;
#[path = "../../src/io/parker.rs"]
mod parker;
mod queue {
    include!("../../../verus-memory/src/box_queue.rs");
}
mod slot {
    include!("../../../verus-memory/loom/tests/support/slot.rs");
}
mod protocol {
    use super::queue::IndexQueue;
    use super::slot::AtomicSlot;
    use loom::{
        sync::{
            atomic::{AtomicU8, Ordering},
            Arc,
        },
        thread,
    };
    include!("../../src/runtime/seat.rs");
    type Lanes = Vec<Lane>;
    fn released(_: &Lanes) {}
    include!("../../src/runtime/handoff_steps.rs");
    macro_rules! items { ($($i:item)*) => { $($i)* }; }
    handoff_steps!(items);
    include!("../../src/runtime/reply/transfer_steps.rs");
    transfer_steps!(items);

    use super::join::*;
    include!("../../../verus-async/src/remote.rs");
    remote_steps!(items);

    #[test]
    fn an_upgraded_abort_races_the_release_and_reuse_of_one_lease() {
        use loom::sync::Mutex;

        loom::model(|| {
            let lanes = Arc::new(vec![Lane::new(1)]);
            let lane = &lanes[0];
            let slot = AtomicSlot::new();
            let result = Slot::<u8, u8>::Waiting(None);
            let old = Arc::new(Mutex::new((Some(Some(1u8)), result)));
            let lease = Lease::claim(&lanes, 0).unwrap();
            stage_slot(&slot, (old.clone(), lease));
            lane.ready.try_push(0).unwrap();
            assert_eq!(lane.ready.try_pop(), Some(0));
            let (owner, credit) = take_slot(&slot);

            // The upgrade succeeded. Request may run after the old
            // owner's grant and the physical cell have both been reused.
            let request = thread::spawn(move || disarm(&mut old.lock().unwrap().0));
            drop(credit);
            let replacement = Lease::claim(&lanes, 0).unwrap();
            let fresh = Arc::new(Mutex::new((Some(Some(2u8)), Slot::Waiting(None))));
            stage_slot(&slot, (fresh, replacement));
            lane.ready.try_push(0).unwrap();
            let retired = {
                let (worker, result) = &mut *owner.lock().unwrap();
                resolve_pair(worker, result, 3).0
            };
            let selected = request.join().unwrap();
            assert_ne!(retired.is_some(), selected.is_some());
            assert_eq!(retired.or(selected), Some(1));
            assert!(Lease::claim(&lanes, 0).is_none());
            assert_eq!(lane.ready.try_pop(), Some(0));
            let (observer, held) = take_slot(&slot);
            assert_eq!(disarm(&mut observer.lock().unwrap().0), Some(2));
            drop(held);
            assert_eq!(lane.free.load(Ordering::Acquire), 1);
        });
    }

    #[test]
    fn changing_neighbor_marks_cannot_skip_the_wrapped_target() {
        for count in [65, 129] {
            loom::model(move || {
                let marks = Arc::new(super::marks::Marks::new(count));
                let ready = IndexQueue::new();
                ready.try_push_local(0).unwrap();
                marks.set(0);
                marks.set(count - 2);
                let writer = marks.clone();
                let producer = thread::spawn(move || {
                    writer.set(count - 3);
                    writer.set(count - 1);
                    writer.set(count - 2);
                });

                // The last partial word has just one lane. For 65 queues
                // the first probe and target share a split word.
                let mut cursor = count - 3;
                let mut visits = 0;
                loop {
                    let lane = marks.next(cursor).unwrap();
                    visits += 1;
                    assert!(visits <= 4);
                    if lane == 0 {
                        assert_eq!(ready.try_pop(), Some(0));
                        break;
                    }
                    assert!((cursor..count).contains(&lane));
                    cursor = advance(lane, count);
                    assert!(!marks.retire(lane, || true));
                }
                producer.join().unwrap();
            });
        }
    }

    #[test]
    fn destination_close_before_or_after_stolen_install() {
        loom::model(|| {
            let free = Arc::new(vec![Lane::new(1)]);
            let target = Arc::new(IndexQueue::new());
            let closer = target.clone();
            let closer = thread::spawn(move || closer.close());
            let lease = Lease::claim(&free, 0).unwrap();
            let slot = AtomicSlot::new();
            stage_slot(&slot, 41usize);
            let task = take_slot(&slot);
            let closed = target.is_closed();
            let accepted = accept_claim(Some((task, lease)), closed);
            assert_eq!(accepted.is_err(), closed);
            drop(accepted);
            assert!(closer.join().unwrap());
            assert_eq!(free[0].free.load(Ordering::Acquire), 1);
        });
    }

    #[test]
    fn transfer_vs_owner_returns_both_leases() {
        loom::model(|| {
            let source = Arc::new(vec![Lane::new(1)]);
            let destination = Arc::new(vec![Lane::new(1)]);
            let queue = Arc::new(IndexQueue::new());
            let lease = Lease::claim(&source, 0).unwrap();
            let slot = Arc::new(AtomicSlot::new());
            stage_slot(&slot, lease);
            queue.try_push(0).unwrap();
            let other = slot.clone();
            let remote = queue.clone();
            let credit = destination.clone();
            let thief = thread::spawn(move || {
                let dst = Lease::claim(&credit, 0).unwrap();
                if let Some(ticket) = remote.try_steal() {
                    let mut task = take_slot(&other);
                    assert_eq!(locate(task.position).1, ticket);
                    drop(transfer_credit(&mut task, dst));
                    assert!(Arc::ptr_eq(&task.lanes, &credit));
                    assert_eq!(credit[0].free.load(Ordering::Acquire), 0);
                    drop(task);
                    true
                } else {
                    false
                }
            });
            queue.close();
            let owned = queue.try_pop();
            if let Some(ticket) = owned {
                let task = take_slot(&slot);
                assert_eq!(locate(task.position).1, ticket);
                drop(task);
            }
            assert_ne!(owned.is_some(), thief.join().unwrap());
            assert_eq!(source[0].free.load(Ordering::Acquire), 1);
            assert_eq!(destination[0].free.load(Ordering::Acquire), 1);
            assert!(slot.try_pop().is_none());
        });
    }

    #[test]
    fn redundant_close_then_owner_drain_preserves_pins_and_credits() {
        loom::model(|| {
            let queue = Arc::new(IndexQueue::new());
            let source = Arc::new(vec![Lane::new(2)]);
            let slots = Arc::new([AtomicSlot::new(), AtomicSlot::new()]);
            for slot in slots.iter() {
                stage_slot(slot, Lease::claim(&source, 0).unwrap());
            }
            queue.try_push_local(0).unwrap();
            queue.try_push(1).unwrap();
            let peer = queue.clone();
            let tasks = slots.clone();
            let closer = thread::spawn(move || {
                let stolen = peer.try_steal_oldest();
                if let Some(id) = stolen {
                    assert_eq!(id, 1);
                    drop(take_slot(&tasks[1]));
                }
                (peer.close(), stolen)
            });
            let first = queue.close();
            assert_eq!(queue.try_pop(), Some(0));
            drop(take_slot(&slots[0]));
            let owned = queue.try_pop();
            if let Some(id) = owned {
                assert_eq!(id, 1);
                drop(take_slot(&slots[1]));
            }
            assert_eq!(queue.try_pop(), None);
            let (remote, stolen) = closer.join().unwrap();
            assert_ne!(first, remote);
            assert_ne!(owned, stolen);
            assert_eq!(source[0].free.load(Ordering::Acquire), 3);
            assert!(slots.iter().all(|slot| slot.try_pop().is_none()));
        });
    }

    #[test]
    fn close_vs_publisher_returns_one_lease() {
        loom::model(|| {
            let queue = Arc::new(IndexQueue::new());
            let source = Arc::new(vec![Lane::new(1)]);
            let slot = Arc::new(AtomicSlot::new());
            let next = queue.clone();
            let free = source.clone();
            let other = slot.clone();
            let writer = thread::spawn(move || {
                let lease = Lease::claim(&free, 0).unwrap();
                let id = locate(lease.position).1;
                stage_slot(&other, lease);
                if next.try_push_local(id).is_err() {
                    drop(take_slot(&other));
                    false
                } else {
                    true
                }
            });
            queue.close();
            let pulled = queue.try_pop();
            if let Some(ticket) = pulled {
                let task = take_slot(&slot);
                assert_eq!(locate(task.position).1, ticket);
                drop(task);
            }
            assert_eq!(pulled.is_some(), writer.join().unwrap());
            assert_eq!(source[0].free.load(Ordering::Acquire), 1);
        });
    }

    #[test]
    fn publication_vs_thief_vs_shutdown() {
        loom::model(|| {
            let source = Arc::new(vec![Lane::new(1)]);
            let slot = Arc::new(AtomicSlot::new());
            let lease = Lease::claim(&source, 0).unwrap();
            stage_slot(&slot, lease);
            let publishing = source.clone();
            let pending = slot.clone();
            let writer = thread::spawn(move || {
                if publishing[0].ready.try_push(0).is_err() {
                    drop(take_slot(&pending));
                    false
                } else {
                    true
                }
            });
            let remote = source.clone();
            let other = slot.clone();
            let thief = thread::spawn(move || {
                if remote[0].ready.try_steal().is_some() {
                    drop(take_slot(&other));
                    true
                } else {
                    false
                }
            });
            let ready = &source[0].ready;
            ready.close();
            let owned = ready.try_pop().is_some();
            if owned {
                drop(take_slot(&slot));
            }
            let sent = writer.join().unwrap();
            let stolen = thief.join().unwrap();
            assert_eq!(usize::from(sent), usize::from(stolen) + usize::from(owned));
            assert_eq!(source[0].free.load(Ordering::Acquire), 1);
            assert!(slot.try_pop().is_none());
        });
    }

    #[test]
    fn returning_a_stolen_credit_preserves_a_competing_pair() {
        loom::model(|| {
            let source = Arc::new(vec![Lane::new(1)]);
            let destination = Arc::new(vec![Lane::new(3)]);
            let mut task = Lease::claim(&source, 0).unwrap();
            let incoming = Lease::claim(&destination, 0).unwrap();
            drop(transfer_credit(&mut task, incoming));
            let reused = Lease::claim(&source, 0).unwrap();
            // Hold the stolen credit until cleanup. Either claim may
            // observe its release or lose a CAS to the returning worker.
            let other = destination.clone();
            let submitter = thread::spawn(move || {
                let first = Lease::claim(&other, 0).unwrap();
                let second = Lease::claim(&other, 0).unwrap();
                (first, second)
            });
            drop(task);
            let (first, second) = submitter.join().unwrap();
            let a = locate(first.position).1;
            let b = locate(second.position).1;
            assert_ne!(a, b);
            let free = destination[0].free.load(Ordering::Acquire);
            assert_eq!(free, 7 & !(1 << a) & !(1 << b));
            assert_eq!(source[0].free.load(Ordering::Acquire), 0);
            let last = Lease::claim(&destination, 0).unwrap();
            assert_eq!(free, 1 << locate(last.position).1);
            assert!(Lease::claim(&destination, 0).is_none());
            drop((first, second, last, reused));
            assert_eq!(destination[0].free.load(Ordering::Acquire), 7);
            assert_eq!(source[0].free.load(Ordering::Acquire), 1);
        });
    }

    #[test]
    fn competing_reservations_are_disjoint() {
        loom::model(|| {
            let source = Arc::new(vec![Lane::new(2)]);
            let free = source.clone();
            let other = thread::spawn(move || Lease::claim(&free, 0).unwrap());
            let local = Lease::claim(&source, 0).unwrap();
            let remote = other.join().unwrap();
            assert_ne!(locate(local.position).1, locate(remote.position).1);
            assert!(Lease::claim(&source, 0).is_none());
            drop((local, remote));
            assert_eq!(source[0].free.load(Ordering::Acquire), 3);
        });
    }
}

mod wakeup {
    use super::queue::IndexQueue;
    use loom::{
        sync::{
            atomic::{fence, AtomicU8, Ordering},
            Arc,
        },
        thread,
    };
    include!("../../src/runtime/idle.rs");

    #[test]
    fn park_registration_or_last_scan_sees_movable_work() {
        loom::model(|| {
            let source = Arc::new(IndexQueue::new());
            let idle = Arc::new(Idle::default());
            let target = idle.clone();
            let queue = source.clone();
            let publisher = thread::spawn(move || {
                queue.try_push(0).unwrap();
                Idle::published();
                target.should_signal(true)
            });
            idle.arm(true);
            let found = source.has_movable();
            let unpark = publisher.join().unwrap();
            assert!(found || unpark);
            idle.leave();
        });
    }

    #[test]
    fn full_worker_cannot_lose_closure_when_skipped_as_thief() {
        loom::model(|| {
            let source = Arc::new(IndexQueue::new());
            let idle = Arc::new(Idle::default());
            let target = idle.clone();
            let queue = source.clone();
            let publisher = thread::spawn(move || {
                queue.close();
                Idle::published();
                assert!(!target.should_signal(true));
                target.should_signal(false)
            });
            idle.arm(false);
            let closed = source.is_closed();
            let unpark = publisher.join().unwrap();
            assert!(closed || unpark);
        });
    }

    #[test]
    fn credit_return_before_full_registration_requires_rescan_or_notification() {
        loom::model(|| {
            let seats = Arc::new(AtomicU8::new(0));
            let idle = Arc::new(Idle::default());
            let target = idle.clone();
            let returned = seats.clone();
            let thief = thread::spawn(move || {
                returned.fetch_or(1, Ordering::Release);
                Idle::published();
                target.should_signal(false)
            });
            let available = seats.load(Ordering::Acquire) != 0;
            idle.arm(available);
            let retry = !available && seats.load(Ordering::Acquire) != 0;
            let unpark = thief.join().unwrap();
            assert!(available || retry || unpark);
        });
    }

    #[test]
    fn concurrent_owner_and_peer_publication_claim_one_unpark_or_leave_visible_work() {
        loom::model(|| {
            let queue = Arc::new(IndexQueue::new());
            let idle = Arc::new(Idle::default());
            let target = idle.clone();
            let admission = queue.clone();
            let peer = thread::spawn(move || {
                admission.try_push(0).unwrap();
                Idle::published();
                target.should_signal(true)
            });
            let owner = idle.clone();
            let local = thread::spawn(move || {
                Idle::published();
                owner.should_signal(false)
            });
            idle.arm(true);
            let found = queue.has_movable();
            let notified = peer.join().unwrap();
            let local_wake = local.join().unwrap();
            assert!(!(notified && local_wake));
            assert!(found || notified || local_wake);
            assert_eq!(queue.try_steal(), Some(0));
            assert_eq!(queue.try_pop(), None);
        });
    }
}

// A waiter's callback runs inside Lease::drop on an armed worker.
mod callback {
    use super::{parker::Token, queue::IndexQueue};
    use loom::{
        sync::{
            atomic::{fence, AtomicU8, Ordering},
            Arc, Condvar, Mutex,
        },
        thread::{self, Thread},
    };
    include!("../../src/runtime/seat.rs");
    include!("../../src/runtime/idle.rs");

    struct Lanes {
        lanes: Vec<Lane>,
        // Taken by the first release, as Vacancy takes its oldest waiter.
        waiter: Mutex<Option<Arc<Gate>>>,
    }
    impl std::ops::Deref for Lanes {
        type Target = [Lane];
        fn deref(&self) -> &[Lane] {
            &self.lanes
        }
    }
    fn released(lanes: &Lanes) {
        let waiter = lanes.waiter.lock().unwrap().take();
        if let Some(gate) = waiter {
            gate.wait();
        }
    }

    // A blocking primitive that sleeps on the same thread token.
    #[derive(Default)]
    struct Gate(Mutex<(bool, Option<Thread>)>);
    impl Gate {
        fn wait(&self) {
            loop {
                {
                    let mut state = self.0.lock().unwrap();
                    if state.0 {
                        return;
                    }
                    state.1 = Some(thread::current());
                }
                thread::park();
            }
        }
        fn open(&self) {
            let sleeper = {
                let mut state = self.0.lock().unwrap();
                state.0 = true;
                state.1.take()
            };
            if let Some(thread) = sleeper {
                thread.unpark();
            }
        }
    }

    use super::slot::AtomicSlot;
    include!("../../src/runtime/handoff_steps.rs");
    include!("../../src/runtime/reply/transfer_steps.rs");
    macro_rules! items { ($($i:item)*) => { $($i)* }; }
    handoff_steps!(items);
    transfer_steps!(items);

    #[test]
    fn synchronized_callback_rejects_the_stolen_lease_after_close() {
        loom::model(|| {
            let gate = Arc::new(Gate::default());
            let source = Arc::new(Lanes {
                lanes: vec![Lane::new(1)],
                waiter: Mutex::new(Some(gate.clone())),
            });
            let dest = Arc::new(Lanes {
                lanes: vec![Lane::new(1)],
                waiter: Mutex::new(None),
            });
            let slot = AtomicSlot::new();
            stage_slot(&slot, Lease::claim(&source, 0).unwrap());
            source[0].ready.try_push(0).unwrap();
            let reserved = Lease::claim(&dest, 0).unwrap();
            assert_eq!(source[0].ready.try_steal(), Some(0));
            let mut job = take_slot(&slot);
            let owner = dest.clone();
            let worker = thread::spawn(move || {
                drop(transfer_credit(&mut job, reserved));
                let claim = accept_claim(Some(job), owner[0].ready.is_closed());
                let rejected = claim.err().expect("synchronized close").unwrap();
                assert!(Arc::ptr_eq(&rejected.lanes, &owner));
                assert_eq!(owner[0].free.load(Ordering::Acquire), 0);
                drop(rejected);
            });
            // The source credit can already belong to a different job.
            // Closing the destination before opening the gate orders the
            // shutdown before the worker's post-callback observation.
            let next = Lease::claim(&source, 0);
            assert!(dest[0].ready.close());
            gate.open();
            worker.join().unwrap();
            assert_eq!(dest[0].free.load(Ordering::Acquire), 1);
            let next = next.or_else(|| Lease::claim(&source, 0)).unwrap();
            assert_eq!(source[0].free.load(Ordering::Acquire), 0);
            drop(next);
            assert_eq!(source[0].free.load(Ordering::Acquire), 1);
        });
    }

    // Sleeps on the thread token, or on the private token of a driver whose
    // kernel queue keeps an interrupt until the owner takes it.
    struct Sleeper {
        driver: Option<(Token, Mutex<bool>, Condvar)>,
    }
    impl Sleeper {
        fn new(driver: bool) -> Self {
            let state = || (Token::new(), Mutex::new(false), Condvar::new());
            Self {
                driver: driver.then(state),
            }
        }
        fn park(&self) {
            let Some((token, interrupt, changed)) = &self.driver else {
                return thread::park();
            };
            if token.prepare() {
                let mut pending = interrupt.lock().unwrap();
                while !std::mem::take(&mut *pending) {
                    pending = changed.wait(pending).unwrap();
                }
                drop(pending);
                token.resume();
            }
        }
        fn unpark(&self, thread: &Thread) {
            let Some((token, interrupt, changed)) = &self.driver else {
                return thread.unpark();
            };
            if token.notify() {
                *interrupt.lock().unwrap() = true;
                changed.notify_one();
            }
        }
    }

    // The worker arms, loses a steal, runs the callback and parks. Loom
    // reports a deadlock if the submission's signal is swallowed.
    fn lost_steal(driver: bool, submit: impl Fn(&IndexQueue) + Send + Sync + 'static) {
        let submit = std::sync::Arc::new(submit);
        let mut model = loom::model::Builder::new();
        model.preemption_bound = Some(3);
        model.check(move || {
            let gate = Arc::new(Gate::default());
            let own = Arc::new(Lanes {
                lanes: vec![Lane::new(1)],
                waiter: Mutex::new(Some(gate.clone())),
            });
            let idle = Arc::new(Idle::default());
            let sleeper = Arc::new(Sleeper::new(driver));
            let sleep = sleeper.clone();
            let (inbox, marker, submit) = (own.clone(), idle.clone(), submit.clone());
            // Only the worker receives tokens. Loom's own join would not
            // tolerate a stray one, so the submitter does the joining.
            let worker = thread::spawn(move || {
                let source = IndexQueue::new();
                let mut raced = false;
                loop {
                    idle.arm(true);
                    if own[0].ready.is_closed() || own[0].ready.try_pop().is_some() {
                        break;
                    }
                    if !std::mem::replace(&mut raced, true) {
                        let lease = Lease::claim(&own, 0).unwrap();
                        assert!(source.try_steal().is_none());
                        drop(lease);
                        // A driver must not depend on the restoration.
                        if !driver {
                            Idle::restore_token();
                        }
                    }
                    sleep.park();
                    idle.leave();
                }
            });
            submit(&inbox[0].ready);
            Idle::published();
            if marker.should_signal(false) {
                sleeper.unpark(worker.thread());
            }
            gate.open();
            worker.join().unwrap();
        });
    }

    #[test]
    fn a_lost_steal_cannot_swallow_a_submission() {
        for driver in [false, true] {
            lost_steal(driver, |ready| ready.try_push_local(0).unwrap());
        }
    }

    #[test]
    fn a_lost_steal_cannot_swallow_closure() {
        for driver in [false, true] {
            lost_steal(driver, |ready| {
                ready.close();
            });
        }
    }
}

// Lane marks between a producer, the owner and a thief. Each sleeps only
// after arming, a fence and a look at the marks.
mod marked {
    use super::{marks::Marks, queue::IndexQueue};
    use loom::{
        sync::{
            atomic::{fence, AtomicU8, Ordering},
            Arc,
        },
        thread,
    };
    include!("../../src/runtime/idle.rs");

    struct Inbox {
        ready: IndexQueue,
        work: Marks,
        owner: Idle,
        thief: Idle,
    }
    fn inbox() -> Arc<Inbox> {
        Arc::new(Inbox {
            ready: IndexQueue::new(),
            work: Marks::new(1),
            owner: Idle::default(),
            thief: Idle::default(),
        })
    }

    #[test]
    fn owner_finds_the_job_or_is_signalled() {
        loom::model(|| {
            let inbox = inbox();
            // A stale mark from an earlier job makes the owner clear it.
            inbox.work.set(0);
            let target = inbox.clone();
            let producer = thread::spawn(move || {
                target.ready.try_push_local(0).unwrap();
                target.work.set(0);
                Idle::published();
                target.owner.should_signal(false)
            });
            let look = || {
                let lane = inbox.work.next(0)?;
                inbox.ready.try_pop().or_else(|| {
                    inbox.work.retire(lane, || inbox.ready.is_empty());
                    let lane = inbox.work.next(0)?;
                    let found = inbox.ready.try_pop();
                    assert!(found.is_some(), "stale mark on {lane}");
                    found
                })
            };
            let early = look();
            inbox.owner.arm(true);
            let late = early.or_else(look);
            let signalled = producer.join().unwrap();
            assert!(late.is_some() || signalled);
            assert!(late.is_some() || look().is_some());
        });
    }

    // The owner clears a stale mark over two fresh jobs and takes only one.
    #[test]
    fn clearing_cannot_hide_the_second_job_from_a_sleeping_thief() {
        let mut model = loom::model::Builder::new();
        model.preemption_bound = Some(3);
        model.check(|| {
            let inbox = inbox();
            inbox.work.set(0);
            let target = inbox.clone();
            let producer = thread::spawn(move || {
                let mut signalled = false;
                for id in 0..2 {
                    target.ready.try_push(id).unwrap();
                    target.work.set(0);
                    Idle::published();
                    signalled |= target.thief.should_signal(true);
                }
                signalled
            });
            let source = inbox.clone();
            let owner = thread::spawn(move || {
                let mut signalled = false;
                if source.ready.try_pop().is_none()
                    && source.work.retire(0, || source.ready.is_empty())
                {
                    Idle::published();
                    signalled = source.thief.should_signal(true);
                    source.ready.try_pop();
                }
                signalled
            });
            inbox.thief.arm(true);
            let seen = inbox.work.any();
            let signalled = producer.join().unwrap() | owner.join().unwrap();
            assert!(seen || signalled || !inbox.ready.has_movable());
        });
    }
}
