#![cfg(feature = "test-clock")]
//! Compare stopped clocks with a list of live registrations after every call.
use proptest::prelude::*;
use ritsu::time::{timeout_at, Elapsed, Interval, MissedTick, TestClock, Timer};
use scopebudget::{assert_wakes, Level::Deny, Scope};
use std::{
    future::Future,
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

struct Observer(usize, Arc<Mutex<Vec<usize>>>);
impl Wake for Observer {
    fn wake(self: Arc<Self>) {
        self.1.lock().unwrap().push(self.0);
    }
}

struct Slot {
    timer: Timer,
    owner: usize,
    deadline: Option<Instant>,
    observer: Option<(usize, usize)>,
}

fn history(ops: Vec<(u8, usize, usize, u64)>) {
    let clocks = [TestClock::new(), TestClock::new()];
    let mut now = clocks.each_ref().map(TestClock::now);
    let mut held = [None, None];
    let mut slots: [Option<Slot>; 5] = std::array::from_fn(|_| None);
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut expected = Vec::new();
    for (id, (op, index, ambient, delay)) in ops.into_iter().enumerate() {
        let clock = &clocks[ambient];
        let step = Duration::from_millis(delay);
        clock.enter(|| match op {
            0 | 1 => {
                let deadline = (op == 0).then_some(now[ambient] + step);
                slots[index] = Some(Slot {
                    timer: deadline.map_or_else(Timer::never, Timer::at),
                    owner: ambient,
                    deadline,
                    observer: None,
                });
            }
            2 => slots[index] = None,
            3 | 4 => {
                if let Some(slot) = &mut slots[index] {
                    let due = now[slot.owner] + step;
                    if op == 3 {
                        slot.timer.set_after(step);
                    } else {
                        slot.timer.set_at(due);
                    }
                    slot.deadline = Some(due);
                    slot.observer = None;
                }
            }
            5..=7 => {
                let slot = slots[index].get_or_insert_with(|| Slot {
                    timer: Timer::after(step),
                    owner: ambient,
                    deadline: Some(now[ambient] + step),
                    observer: None,
                });
                let observer = Arc::new(Observer(id, log.clone()));
                let waker = Waker::from(observer);
                let actual = Pin::new(&mut slot.timer).poll(&mut Context::from_waker(&waker));
                let want = match slot.deadline {
                    None => Poll::Pending,
                    Some(due) if due <= now[slot.owner] => {
                        slot.deadline = None;
                        Poll::Ready(due)
                    }
                    Some(_) => {
                        // A repoll changes the observer but keeps the original tie break.
                        let stamp = slot.observer.as_ref().map_or(id, |x| x.0);
                        slot.observer = Some((stamp, id));
                        Poll::Pending
                    }
                };
                assert_eq!(actual, want);
            }
            8 => {
                let hold = &mut held[ambient];
                *hold = hold.is_none().then(|| clock.hold_auto_advance());
            }
            _ => {
                let mut queue = Vec::new();
                for (i, slot) in slots.iter().enumerate() {
                    if let Some(slot) = slot.as_ref().filter(|s| s.owner == ambient) {
                        if let Some((stamp, _)) = &slot.observer {
                            queue.push((slot.deadline.unwrap(), *stamp, i));
                        }
                    }
                }
                queue.sort_unstable();
                if op == 9 {
                    clock.advance(step);
                    now[ambient] += step;
                } else {
                    let advance = held[ambient].is_none() && !queue.is_empty();
                    assert_eq!(clock.advance_to_next(), advance);
                    if advance {
                        now[ambient] = queue[0].0;
                    }
                }
                for (due, _, i) in queue {
                    if due > now[ambient] {
                        break;
                    }
                    let (_, observer) = slots[i].as_mut().unwrap().observer.take().unwrap();
                    expected.push(observer);
                }
            }
        });
        assert_eq!(clocks.each_ref().map(TestClock::now), now);
        assert_eq!(*log.lock().unwrap(), expected);
        let live = slots
            .iter()
            .flatten()
            .filter(|s| s.observer.is_some())
            .count();
        assert_eq!(Arc::strong_count(&log), live + 1);
    }
    drop(slots);
    drop(held);
    for clock in clocks {
        assert!(!clock.advance_to_next());
    }
    assert_eq!(Arc::strong_count(&log), 1);
}

proptest! {
    #[test]
    fn expiry_uses_origin_clock_latest_waker_and_first_enrollment_order(
        ops in prop::collection::vec((0u8..11, 0usize..5, 0usize..2, 0u64..6), 1..160),
    ) {
        history(ops);
    }
}

fn periodic(period: Duration, ops: Vec<(u8, u64, u64, bool)>) {
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Relaxed);
        }
    }

    let clock = TestClock::new();
    clock.enter(|| {
        let mut due = clock.now();
        let mut ticks = Interval::new(period).unwrap();
        let wakes = Arc::new(Count::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        for (choice, limit, jump, cancel) in ops {
            let now = clock.now();
            let until = now + Duration::from_millis(limit);
            let policy = match choice {
                0 => MissedTick::Burst,
                1 => MissedTick::Skip,
                2 => MissedTick::Delay,
                _ => {
                    due = until;
                    ticks.reset_at(due);
                    continue;
                }
            };
            ticks.set_policy(policy);
            let pending = due > now && until > now;
            let wake_count = if pending {
                usize::from(limit <= jump) + usize::from(due <= now + Duration::from_millis(jump))
            } else {
                0
            };
            let outcome = {
                let mut race = pin!(timeout_at(until, ticks.tick()));
                let first = race.as_mut().poll(&mut cx);
                assert_eq!(first.is_pending(), pending);
                assert_wakes!(
                    Scope::new("ritsu::time::TestClock::advance::periodic_race", Deny),
                    &wakes.0,
                    wake_count,
                    {
                        clock.advance(Duration::from_millis(jump));
                    }
                );
                if pending && !cancel {
                    race.as_mut().poll(&mut cx)
                } else {
                    first
                }
            };
            assert_eq!(wakes.0.swap(0, Relaxed), wake_count);
            let later = clock.now();
            let observed = if pending && !cancel { later } else { now };
            let expected = if due <= observed {
                let delivered = due;
                due += period;
                match policy {
                    MissedTick::Skip => {
                        while due <= observed {
                            due += period;
                        }
                    }
                    MissedTick::Delay => due = observed + period,
                    MissedTick::Burst => {}
                }
                Poll::Ready(Ok(Some(delivered)))
            } else if until <= observed {
                Poll::Ready(Err(Elapsed))
            } else {
                Poll::Pending
            };
            assert_eq!(outcome, expected);
            assert_eq!(ticks.deadline(), Some(due));
            assert!(!clock.advance_to_next());
        }
    });
}

proptest! {
    #[test]
    fn tick_deadline_survives_timeouts_cancellation_and_missed_ticks(
        period in 1u64..12,
        ops in prop::collection::vec((0u8..4, 0u64..12, 0u64..15, any::<bool>()), 1..80),
    ) {
        periodic(Duration::from_millis(period), ops);
    }
}
