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
fn system_model_core() {
    for path in include_str!("../../../../scripts/models/Core.trace")
        .trim()
        .split("\n\n")
    {
        let (marks, mut me) = Marks::new(2);
        let mut gate = State::new();
        let mut first = true;
        let mut queue = Queue::new(());
        let mut publishing = None;
        let driver = Driver::new(2, Duty::new(2, true).0).unwrap();
        let timer = Arc::<Count>::default();
        let phase = Phase::default();
        for line in path.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [op, a, b, job, event, stage, interval, quiet] = fields[..] else {
                panic!("{line}")
            };
            let i = usize::from(op.ends_with('B'));
            match op {
                "ParkA" | "ParkB" => {
                    marks.set_asleep(&mut me[i]);
                    gate.enter();
                    assert!(marks.try_park(&mut me[i]));
                }
                "WakeA" | "WakeB" => {
                    assert!(marks.take_token(&mut me[i]));
                    marks.stay_awake(&mut me[i]);
                    first |= gate.leave();
                }
                "Publish" => publishing = Some(42),
                "Queue" => {
                    let ticket = queue.enqueue(0, publishing.take().unwrap(), false, false);
                    if let Ok(wake) = marks.tell(ticket) {
                        assert!(marks.wake(wake).is_some());
                    }
                }
                "Patrol" => {
                    let wake = marks.hit(marks.aim(1), &mut None).ok().unwrap();
                    assert!(marks.wake(wake).is_some());
                }
                "Poll" => assert_eq!(queue.pop(), Some(42)),
                "Steal" => {
                    let mut thief = Queue::new(());
                    thief.haul(1, queue.take_half(1)).by_itself();
                    assert_eq!(thief.pop(), Some(42));
                }
                "Ready" => {
                    driver.alarm(Some(0), Instant::now(), timer.clone().into());
                }
                "Look" => {
                    let action = gate.look(&[0, 0], &[0, 0]);
                    if action == Action::Collect && !first && driver.duty.is_used() {
                        crate::task::deliver(driver.rescue(&mut Scratch::new(4)));
                    }
                    first = action == Action::Rest;
                }
                "Shutdown" => phase.raise(Stage::Stopping),
                "Deadline" => {
                    phase.raise(Stage::Ending);
                    gate.stop();
                    assert_eq!(gate.look(&[0, 0], &[0, 0]), Action::Stop);
                    driver.close().run();
                    publishing = None;
                }
                "StopA" | "StopB" | "ResumeA" | "ResumeB" => (),
                _ => panic!("{line}"),
            }
            for (worker, state) in [a, b].into_iter().enumerate() {
                assert_eq!(marks.is_parked(worker), state == "Park", "{line}");
            }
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
            assert_eq!(queue.len(), usize::from(job == "Queue"));
            assert_eq!(publishing.is_some(), job == "Publish");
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
        let mut next = None;
        let reentrant = path.contains("ReturnB Refunded");
        let mut grant = None;
        let successor = Arc::<Count>::default();
        let replacement = Arc::<FailOnce>::default();
        for line in path.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [op, head, tail, seat, calls] = fields[..] else {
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
                    let mut retry = Box::pin(pool.retry_seat());
                    assert!(poll(&mut retry, &successor.clone().into()).is_pending());
                    next = Some(retry);
                }
                "ReturnB" if reentrant => continue,
                "CancelB" | "ReturnB" => drop(next.take().unwrap()),
                "CancelA" => drop(first.take().unwrap()),
                // These four transitions run inside the single outer reserve poll.
                "Replace" | "ObserverDrop" | "Panic" => continue,
                "Recheck" | "PollA" => {
                    let waker = replacement.clone().into();
                    if let Poll::Ready(result) = poll(first.as_mut().unwrap(), &waker) {
                        grant = Some(result.unwrap());
                    }
                }
                "Release" => drop(grant.take().unwrap()),
                _ => panic!("{line}"),
            }
            assert_eq!(
                replacement.0.load(SeqCst),
                calls.parse::<usize>().unwrap(),
                "{line}"
            );
            assert_eq!(
                successor.calls(),
                usize::from(matches!(tail, "Notified" | "Done"))
            );
            assert_eq!(grant.is_some(), head == "Claimed", "{line}");
            assert_eq!(pool.try_seat().is_some(), seat == "Free", "{line}");
        }
    }
}
