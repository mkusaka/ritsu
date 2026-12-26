//! Timers and intervals under a stopped test clock against exact models.

use ritsu::{
    io::{now, sleep, timeout, Interval, MissedTick, TestClock, Timer},
    LocalExecutor,
};
use ritsu_stress::adapter::{join, spawn, Place, CONSTRUCTORS};
use ritsu_stress::chaos::{block_on, cut};
use ritsu_stress::{model, note, stress, Probe, Rng};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn ticks(rng: &mut Rng, end: usize) -> Duration {
    Duration::from_millis(rng.below(end) as u64)
}

#[test]
fn test_clock_model() {
    model("test_clock_model", 100, |rng, steps| {
        let clock = TestClock::new();
        let start = clock.now();
        let mut time = Duration::ZERO;
        // Deadline, and whether the timer was registered by a poll.
        let mut timers: Vec<(Duration, Probe<'_, _>)> = Vec::new();
        for _ in 0..steps {
            let index = rng.below(timers.len().max(1));
            match rng.below(10) {
                0..=2 => {
                    let wait = ticks(rng, 50);
                    note(|| format!("timer after {wait:?}"));
                    let timer = clock.enter(|| {
                        assert_eq!(now(), start + time);
                        Timer::after(wait)
                    });
                    timers.push((time + wait, Probe::new(timer)));
                }
                3..=5 if !timers.is_empty() => {
                    // Polling outside the clock does not change its owner.
                    let (due, probe) = &mut timers[index];
                    let ready = probe.poll(rng.chance(50)).is_ready();
                    note(|| format!("poll {index}: {ready}"));
                    assert_eq!(ready, *due <= time, "timer {index} at {time:?}");
                    if ready {
                        assert_eq!(timers.swap_remove(index).1.retire(), 0);
                    }
                }
                6 if !timers.is_empty() => {
                    note(|| format!("drop {index}"));
                    assert_eq!(timers.swap_remove(index).1.retire(), 0);
                }
                7 | 8 => {
                    let step = ticks(rng, 40);
                    note(|| format!("advance {step:?}"));
                    clock.advance(step);
                    time += step;
                }
                _ => {
                    let hold = rng.chance(20).then(|| clock.hold_auto_advance());
                    let pending = timers.iter().filter(|(_, t)| t.polled() && !t.woken());
                    let next = pending.map(|(due, _)| *due).min();
                    let moved = clock.advance_to_next();
                    note(|| format!("advance to {next:?}: {moved}"));
                    assert_eq!(moved, next.is_some() && hold.is_none());
                    if moved {
                        time = next.unwrap();
                    }
                }
            }
            assert_eq!(clock.now(), start + time);
            for (due, probe) in timers.iter().filter(|(_, probe)| probe.polled()) {
                assert_eq!(probe.woken(), *due <= time, "wake for {due:?} at {time:?}");
            }
        }
    });
}

/// Tasks sleep under automatic time. Every wait takes exactly its length.
#[test]
fn automatic_time_is_exact() {
    model("automatic_time_is_exact", 30, |rng, steps| {
        let clock = TestClock::new();
        let start = clock.now();
        let executor = LocalExecutor::new();
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut latest = Duration::ZERO;
        let mut tasks = Vec::new();
        for _ in 0..steps.min(8) {
            let mut dice = rng.fork();
            let mut expected = Duration::ZERO;
            let waits: Vec<_> = (0..dice.range(1, 5))
                .map(|_| ticks(&mut dice, 100))
                .collect();
            expected += waits.iter().sum::<Duration>();
            latest = latest.max(expected);
            let log = log.clone();
            tasks.push(executor.spawn_local(async move {
                for wait in waits {
                    let before = now();
                    if dice.chance(30) {
                        let forever = std::future::pending::<()>();
                        assert!(timeout(wait, forever).await.is_err());
                    } else {
                        sleep(wait).await;
                    }
                    assert_eq!(now() - before, wait);
                    log.borrow_mut().push(now());
                }
                assert_eq!(now() - start, expected);
            }));
        }
        clock.run_until(&executor, async {
            for task in tasks {
                task.await.unwrap();
            }
        });
        assert_eq!(clock.now() - start, latest);
        assert!(log.borrow().is_sorted(), "time went back");
    });
}

#[test]
fn interval_model() {
    model("interval_model", 60, |rng, steps| {
        let clock = TestClock::new();
        let start = clock.now();
        let period = Duration::from_millis(rng.range(1, 20) as u64);
        let policy = [MissedTick::Burst, MissedTick::Skip, MissedTick::Delay][rng.below(3)];
        note(|| format!("{policy:?} every {period:?}"));
        let mut interval = clock.enter(|| Interval::new(period).unwrap());
        interval.set_policy(policy);
        let (mut time, mut next) = (Duration::ZERO, Duration::ZERO);
        for _ in 0..steps {
            assert_eq!(interval.deadline(), Some(start + next));
            if rng.chance(50) {
                let step = ticks(rng, 40);
                clock.advance(step);
                time += step;
            } else if rng.chance(10) {
                next = time + ticks(rng, 30);
                interval.reset_at(start + next);
            }
            // A dropped tick changes nothing.
            let tick = block_on(cut(interval.tick(), 0));
            note(|| format!("tick at {time:?}: {}", tick.is_some()));
            assert_eq!(tick.is_some(), next <= time);
            if let Some(due) = tick {
                assert_eq!(due, Some(start + next));
                let late = time - next;
                next = match policy {
                    MissedTick::Burst => next + period,
                    MissedTick::Delay => time + period,
                    MissedTick::Skip => {
                        let missed = late.as_nanos() / period.as_nanos();
                        next + period * (missed as u32 + 1)
                    }
                };
            }
        }
    });
}

/// The same schedule on workers, advanced from outside.
#[test]
fn scoped_time_on_workers() {
    stress("scoped_time_on_workers", |rng| {
        let (_, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
        let runtime = make(rng.range(1, 3), 16).unwrap();
        let clock = TestClock::new();
        let start = clock.now();
        let tasks: Vec<_> = (0..rng.range(1, 8))
            .map(|_| {
                let mut dice = rng.fork();
                let work = clock.scope(async move {
                    for _ in 0..dice.range(1, 6) {
                        let (before, wait) = (now(), ticks(&mut dice, 5000));
                        sleep(wait).await;
                        assert!(now() - before >= wait, "woke early");
                    }
                    now() - start
                });
                spawn(&runtime.spawner(), Place::Any, work).unwrap()
            })
            .collect();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    clock.advance_to_next();
                    std::thread::yield_now();
                }
            });
            struct Stop<'a>(&'a std::sync::atomic::AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            let _stop = Stop(&done);
            for task in tasks {
                assert!(block_on(join(task)).expect("a task failed") <= clock.now() - start);
            }
        });
        runtime.shutdown();
    });
}
