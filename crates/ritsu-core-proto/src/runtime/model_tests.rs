//! Selected TLC paths, not a refinement proof. No OS waits or live worker races.
use super::{one, poll, Count, FailOnce, Release};
use crate::{
    closing::{Phase, Stage},
    driver::{Driver, Scratch},
    duty::Duty,
    marks::Marks,
    runtime::{
        arming::{Action, State},
        queue::Queue,
    },
    scope::{Limits, Scope},
};
use std::{
    sync::{atomic::Ordering::SeqCst, Arc},
    task::{Poll, Waker},
    time::Instant,
};

#[test]
fn half_transfer_reuses_the_buffer_and_keeps_the_victim_order() {
    let mut victim = Queue::new(());
    let mut thief = Queue::new(());
    let mut scratch = Vec::with_capacity(3);
    let base = scratch.as_ptr();
    victim.enqueue(0, 99, true, false).by_itself();
    for task in 0..5 {
        victim.enqueue(0, task, false, false).by_itself();
    }
    for want in [&[0, 1, 2][..], &[3][..], &[4][..]] {
        victim.take_into(victim.half(5), &mut scratch);
        assert_eq!(scratch, want);
        thief.keep(1, &mut scratch).by_itself();
        assert!(scratch.is_empty());
        assert_eq!(scratch.as_ptr(), base);
    }
    assert_eq!(victim.pop(), Some(99));
    assert_eq!(victim.pop(), None);
    assert_eq!(
        thief.movable.into_iter().collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
}

#[test]
fn system_model_core() {
    for path in include_str!("../../../../scripts/models/Core.trace")
        .trim()
        .split("\n\n")
    {
        let (marks, mut me) = Marks::new(3);
        let mut gate = State::new();
        let mut first = true;
        let mut queue = Queue::new(());
        let mut publishing = Vec::new();
        let mut tickets = Vec::new();
        let mut claims = Vec::new();
        let mut completed = Vec::new();
        let mut next = 0;
        let driver = Driver::new(3, Duty::new(3, true).0).unwrap();
        let timer = Arc::<Count>::default();
        let phase = Phase::default();
        for line in path.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [op, a, token, parked, bells, pending, inserted, tells, wakes, served, event, stage, interval, quiet] =
                fields[..]
            else {
                panic!("{line}")
            };
            let count = |s: &str| s.parse::<usize>().unwrap();
            match op {
                "Arm" => {
                    gate.enter();
                    marks.set_asleep(&mut me[0]);
                }
                "Check" => assert_eq!(queue.len(), 0),
                "Found" => assert_ne!(queue.len(), 0),
                "Refused" => {
                    assert!(!marks.try_park(&mut me[0]));
                    assert!(marks.take_token(&mut me[0]));
                }
                "ParkA" => assert!(marks.try_park(&mut me[0])),
                "ParkB" => {
                    let helper = &mut me[count(parked)];
                    marks.set_asleep(helper);
                    gate.enter();
                    assert!(marks.try_park(helper));
                }
                "WakeA" | "Spurious" => {
                    assert_eq!(marks.take_token(&mut me[0]), op == "WakeA");
                }
                "LeaveA" => {
                    marks.stay_awake(&mut me[0]);
                    first |= gate.leave();
                }
                "WakeB" => {
                    assert!(marks.take_token(&mut me[1]));
                    marks.stay_awake(&mut me[1]);
                    first |= gate.leave();
                }
                "Publish" => {
                    next += 1;
                    publishing.push(next);
                }
                "Queue" => tickets.push(queue.enqueue(0, publishing.pop().unwrap(), false, false)),
                "Tell" => {
                    if let Ok(wake) = marks.tell(tickets.pop().unwrap()) {
                        claims.push(wake);
                    }
                }
                "SetToken" => assert_eq!(marks.wake(claims.pop().unwrap()).is_some(), a == "Park"),
                "Patrol" => {
                    let wake = marks.hit(marks.aim(1), &mut None).ok().unwrap();
                    assert!(marks.wake(wake).is_some());
                }
                "Poll" => completed.push(queue.pop().unwrap()),
                "Steal" => {
                    let mut thief = Queue::new(());
                    let mut taken = Vec::with_capacity(1);
                    queue.take_into(queue.half(1), &mut taken);
                    thief.keep(1, &mut taken).by_itself();
                    completed.push(thief.pop().unwrap());
                }
                "Ready" => {
                    driver.alarm(Some(0), Instant::now(), timer.clone().into());
                }
                "WorkerIO" => driver.deliver(&mut Scratch::new(4)),
                "Look" => {
                    let action = gate.look(&[0; 3], &[0; 3]);
                    if action == Action::Collect && !first && driver.duty.is_used() {
                        let mut batch = Scratch::new(4);
                        driver.rescue(&mut batch);
                        batch.deliver_wakers();
                    }
                    first = action == Action::Rest;
                }
                "Shutdown" => phase.raise(Stage::Stopping),
                "Deadline" => {
                    phase.raise(Stage::Ending);
                    gate.stop();
                    assert_eq!(gate.look(&[0, 0], &[0, 0]), Action::Stop);
                    driver.close().run();
                    publishing.clear();
                    tickets.clear();
                    claims.clear();
                    while queue.pop().is_some() {}
                }
                "StopA" | "StopB" | "ResumeA" | "ResumeB" => (),
                _ => panic!("{line}"),
            }
            assert_eq!(
                marks.is_parked(0),
                a == "Park" && token == "FALSE",
                "{line}"
            );
            assert_eq!(
                (1..3).filter(|&i| marks.is_parked(i)).count(),
                count(parked)
            );
            assert_eq!(
                gate.sleepers,
                count(parked)
                    + count(bells)
                    + usize::from(matches!(a, "Arm" | "Check" | "Park" | "Back"))
            );
            assert_eq!(gate.quiet, quiet == "TRUE", "{line}");
            assert_eq!(
                if gate.resting {
                    "0"
                } else if first {
                    "1"
                } else {
                    "10"
                },
                interval
            );
            assert_eq!(queue.len(), count(inserted) - count(served));
            assert_eq!(completed.len(), count(served));
            assert_eq!(publishing.len(), count(pending));
            assert_eq!(tickets.len(), count(tells));
            assert_eq!(claims.len(), count(wakes));
            assert_eq!(
                timer.calls(),
                usize::from(matches!(event, "Sent" | "Closed")),
                "{line}"
            );
            assert_eq!(phase.now().stops_polling(), stage != "Open");
            assert_eq!(driver.is_closed(), stage == "Ended");
        }
    }
}

#[test]
fn system_model_handoff() {
    for path in include_str!("../../../../scripts/models/Handoff.trace")
        .trim()
        .split("\n\n")
    {
        let (_rt, pool, held) = one();
        let scope = Scope::new(
            pool.clone(),
            Limits {
                tasks: Some(1),
                ..Limits::default()
            },
        );
        let mut first = Box::pin(scope.reserve());
        assert!(poll(&mut first, &Arc::new(Release(Some(held))).into()).is_pending());
        let mut first = Some(first);
        let inner_scope = Scope::new(
            pool.clone(),
            Limits {
                tasks: Some(2),
                ..Limits::default()
            },
        );
        let mut next = None;
        let mut last = None;
        let last_notice = Arc::<Count>::default();
        let reentrant = path.contains("ReturnB Refunded");
        let mut grant = None;
        let successor = Arc::<Count>::default();
        let replacement = Arc::<FailOnce>::default();
        let normal = Arc::<Count>::default();
        let delivered = path.contains("Delivered");
        for line in path.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [op, head, tail, seat, calls, third, inner] = fields[..] else {
                panic!("{line}")
            };
            match op {
                "Join" if reentrant => {
                    let signal = Waker::from(successor.clone());
                    super::on_release(&pool, move |_, seat| {
                        signal.wake();
                        drop(seat);
                    });
                }
                "Join" => {
                    let mut retry = Box::pin(inner_scope.reserve());
                    assert!(poll(&mut retry, &successor.clone().into()).is_pending());
                    next = Some(retry);
                }
                "Nest" => {
                    let mut reserve = Box::pin(inner_scope.reserve());
                    assert!(poll(&mut reserve, &last_notice.clone().into()).is_pending());
                    last = Some(reserve);
                }
                "ReturnC" | "CancelC" => drop(last.take().unwrap()),
                "ReturnB" if reentrant => continue,
                "PanicB" | "PanicC" => {
                    let held = if op == "PanicB" {
                        next.take()
                    } else {
                        last.take()
                    };
                    let unwound =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            let _held = held.unwrap();
                            panic!("holder");
                        }));
                    assert!(unwound.is_err());
                }
                "CancelB" | "ReturnB" => drop(next.take().unwrap()),
                "CancelA" => drop(first.take().unwrap()),
                // These four transitions run inside the single outer reserve poll.
                "Replace" | "ObserverDrop" | "Panic" => continue,
                "Recheck" | "PollA" | "Delivered" => {
                    let waker = if delivered {
                        normal.clone().into()
                    } else {
                        replacement.clone().into()
                    };
                    if let Poll::Ready(result) = poll(first.as_mut().unwrap(), &waker) {
                        grant = Some(result.unwrap());
                    }
                }
                "Release" => drop(grant.take().unwrap()),
                _ => panic!("{line}"),
            }
            assert_eq!(
                replacement.0.load(SeqCst) + normal.calls(),
                calls.parse::<usize>().unwrap(),
                "{line}"
            );
            assert_eq!(
                successor.calls(),
                usize::from(matches!(tail, "Notified" | "Done" | "Unwound"))
            );
            assert_eq!(
                last_notice.calls(),
                usize::from(matches!(third, "Notified" | "Done" | "Unwound"))
            );
            if !reentrant {
                assert_eq!(
                    usize::from(next.is_some()) + usize::from(last.is_some()),
                    inner.parse::<usize>().unwrap()
                );
            }
            assert_eq!(grant.is_some(), head == "Claimed", "{line}");
            assert_eq!(pool.try_seat().is_some(), seat == "Free", "{line}");
        }
    }
}
