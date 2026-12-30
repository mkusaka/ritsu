//! A test clock that drives the tasks of the new core. From the tests of an executor in
//! crates/ritsu/tests/test_clock.rs. What only concerns the clock is tested there.
#![cfg(feature = "test-clock")]
use ritsu::channel::oneshot;
use ritsu_core_proto::{
    local::spawn_local,
    runtime::{Builder, Runtime, Spawner},
    scope::{Limits, Scope},
    supervise::{add_spawned, CancellationToken, ChildSpec, Monotonic, Restart, Supervisor},
    task::JoinError,
    time::{now, run_until, sleep, TestClock},
};
use std::{
    future::{pending, Future},
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Waker},
    time::{Duration, Instant},
};

const HOUR: Duration = Duration::from_secs(3_600);
const LIMIT: Duration = Duration::from_secs(60);

/// Ends the process instead of waiting for an hour.
fn with<T>(workers: usize, test: impl FnOnce(&TestClock, &Runtime) -> T) -> T {
    let (ended, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress within {LIMIT:?}");
            std::process::abort();
        }
    });
    let runtime = Builder::new(workers).build().unwrap();
    let output = test(&TestClock::new(), &runtime);
    runtime.shutdown(LIMIT).unwrap();
    drop(ended);
    output
}

#[test]
fn an_idle_runtime_visits_deadlines_in_order() {
    for workers in [1, 3] {
        with(workers, |clock, runtime| {
            let start = clock.now();
            let log = Arc::new(Mutex::new(Vec::new()));
            run_until(clock, runtime, async {
                let mut group = runtime.group();
                for hours in [3, 1, 2] {
                    let log = log.clone();
                    group.spawn(async move {
                        sleep(hours * HOUR).await;
                        log.lock().unwrap().push((hours, now()));
                        // A local task of the same worker has the clock as well.
                        let (done, waits) = oneshot::channel();
                        spawn_local(async {
                            sleep(HOUR / 2).await;
                            done.send(()).unwrap();
                        })
                        .detach();
                        waits.await.unwrap();
                    });
                }
                for result in group.join_all().await {
                    result.unwrap();
                }
            });
            let expected = [1, 2, 3].map(|hours| (hours, start + hours * HOUR));
            assert_eq!(*log.lock().unwrap(), expected);
            assert_eq!(clock.now() - start, 3 * HOUR + HOUR / 2);
        });
    }
}

// The clock must not jump while a task computes, on whatever worker.
#[test]
fn time_stands_still_while_a_task_can_run() {
    with(3, |clock, runtime| {
        let start = clock.now();
        run_until(clock, runtime, async {
            let sleeper = runtime.spawn(sleep(HOUR));
            let mut set = runtime.join_set();
            for _ in 0..8 {
                set.spawn(async move {
                    for _ in 0..50 {
                        assert_eq!(now(), start, "it jumped too early");
                        std::thread::yield_now();
                        ritsu::coop::yield_now().await;
                    }
                });
            }
            while let Some((_, result)) = set.join_next().await {
                result.unwrap();
            }
            assert_eq!(now(), start);
            sleeper.await.unwrap();
        });
        assert_eq!(clock.now() - start, HOUR);
    });
}

#[test]
fn a_running_blocking_job_does_not_hold_virtual_time() {
    with(1, |clock, runtime| {
        let start = clock.now();
        let (started, ready) = oneshot::channel();
        let (release, wait) = mpsc::channel();
        run_until(clock, runtime, async {
            let job = runtime.spawn(ritsu::blocking::spawn(move || {
                started.send(()).unwrap();
                wait.recv_timeout(LIMIT).unwrap();
            }));
            ready.await.unwrap();
            sleep(HOUR).await;
            assert_eq!(now(), start + HOUR);
            release.send(()).unwrap();
            job.await.unwrap().unwrap();
        });
    });
}

#[test]
fn a_hold_stops_automatic_time_until_external_work_finishes() {
    with(2, |clock, runtime| {
        let start = clock.now();
        let hold = clock.hold_auto_advance();
        let (send, receive) = oneshot::channel();
        let outside = std::thread::spawn({
            let clock = clock.clone();
            move || {
                std::thread::sleep(Duration::from_millis(20));
                assert_eq!(clock.now(), start, "it moved under the hold");
                send.send(7).unwrap();
                drop(hold);
            }
        });
        run_until(clock, runtime, async {
            let sleeper = runtime.spawn(sleep(HOUR));
            assert_eq!(receive.await, Ok(7));
            sleeper.await.unwrap();
        });
        outside.join().unwrap();
        assert_eq!(clock.now() - start, HOUR);
    });
}

#[test]
fn code_outside_keeps_the_time_of_the_system() {
    with(2, |clock, runtime| {
        // Not under the clock, although the same runtime runs both.
        let before = Instant::now();
        runtime.block_on(sleep(Duration::from_millis(5)));
        assert!(before.elapsed() >= Duration::from_millis(5));
        let start = clock.now();
        // By hand and for one task only, which is what `scope` is for.
        let task = runtime.spawn(clock.scope(sleep(HOUR)));
        while !task.is_finished() {
            clock.advance_to_next();
            std::thread::yield_now();
        }
        assert_eq!(clock.now() - start, HOUR);
        // Now the clock of the system is back for all.
        run_until(clock, runtime, async { sleep(HOUR).await });
        let there = runtime.block_on(runtime.spawn(async { now() })).unwrap();
        assert!(there < start + HOUR);
    });
}

#[test]
fn a_scope_and_a_supervisor_go_by_the_clock() {
    with(2, |clock, runtime| {
        let start = clock.now();
        run_until(clock, runtime, async {
            let limits = Limits {
                time: Some(HOUR),
                ..Limits::default()
            };
            let scope = Scope::new(runtime.spawner(), limits);
            let task = scope.try_spawn(pending::<()>()).unwrap();
            assert_eq!(task.await, Err(JoinError::Late));
            assert_eq!(now() - start, HOUR);
            assert_eq!(scope.used().time, Some(HOUR));
            // One that is dropped leaves no deadline behind.
            drop(Scope::new(runtime.spawner(), limits));

            let stop = CancellationToken::new();
            let clock = Monotonic::default();
            let group = Supervisor::<io::Error, _>::with_clock(stop.clone(), clock);
            let runs = Arc::new(AtomicUsize::new(0));
            let count = runs.clone();
            let mut spec = ChildSpec::new(Restart::Always);
            spec.backoff.initial = HOUR;
            spec.backoff.cap = HOUR;
            add_spawned(&group.handle(), spec, &runtime.spawner(), move |_| {
                if count.fetch_add(1, SeqCst) == 2 {
                    stop.cancel();
                }
                async { Ok(()) }
            })
            .unwrap();
            group.run().await;
            assert_eq!(runs.load(SeqCst), 3);
            assert_eq!(now() - start, 3 * HOUR);
        });
    });
}

#[test]
fn only_one_clock_drives_a_runtime() {
    with(1, |clock, runtime| {
        run_until(clock, runtime, async {
            let other = catch_unwind(AssertUnwindSafe(|| {
                run_until(&TestClock::new(), runtime, async {});
            }));
            assert!(other.is_err());
            // The first one goes on.
            runtime.spawn(sleep(HOUR)).await.unwrap();
        });
        // And a panic lets go of it.
        let failed = catch_unwind(AssertUnwindSafe(|| {
            run_until(clock, runtime, async { panic!("scripted") });
        }));
        assert!(failed.is_err());
        run_until(clock, runtime, sleep(HOUR));
    });
}

#[test]
fn a_sleep_keeps_the_clock_under_which_it_was_made() {
    with(1, |clock, runtime| {
        let mut wait = pin!(clock.enter(|| sleep(HOUR)));
        // Polled outside, without any runtime.
        let mut context = Context::from_waker(Waker::noop());
        assert!(wait.as_mut().poll(&mut context).is_pending());
        clock.advance(HOUR);
        assert!(wait.as_mut().poll(&mut context).is_ready());
        assert!(Spawner::current().is_none());
        drop(runtime.spawner());
    });
}

#[test]
fn a_spawn_that_waits_for_a_place_in_the_runtime_lets_the_clock_go_on() {
    let runtime = Builder::new(2).limit(1).build().unwrap();
    let clock = TestClock::new();
    let start = clock.now();
    let waited = run_until(&clock, &runtime, async {
        let spawner = runtime.spawner();
        let first = spawner.spawn(sleep(HOUR));
        // Only the end of the first one makes room.
        let second = spawner.spawn_wait(async { now() }).await;
        first.await.unwrap();
        second.await.unwrap() - start
    });
    assert_eq!(waited, HOUR);
    runtime.shutdown(LIMIT).unwrap();
}
