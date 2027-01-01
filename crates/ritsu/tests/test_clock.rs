#![cfg(feature = "test-clock")]
//! No assertion depends on how fast this process runs. Each case has a real
//! time limit so that a lost wakeup fails instead of hanging.
use ritsu::{
    channel::oneshot,
    coop::yield_now,
    time::{now, sleep, timeout, timeout_at, Elapsed, Interval, MissedTick, TestClock, Timer},
    LocalExecutor, Runtime,
};
use std::{
    cell::RefCell,
    future::{pending, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    rc::Rc,
    sync::{mpsc, Arc, Mutex},
    task::{Context, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const HOUR: Duration = Duration::from_secs(3600);
const MS: Duration = Duration::from_millis(1);

fn bounded(case: impl FnOnce() + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        case();
        let _ = tx.send(());
    });
    match rx.recv_timeout(Duration::from_secs(120)) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("the case did not finish"),
        _ => worker.join().unwrap(),
    }
}

fn poll<F: Future + Unpin>(future: &mut F, waker: &Waker) -> bool {
    Pin::new(future)
        .poll(&mut Context::from_waker(waker))
        .is_ready()
}

struct Log(Arc<Mutex<Vec<usize>>>, usize);
impl Wake for Log {
    fn wake(self: Arc<Self>) {
        self.0.lock().unwrap().push(self.1);
    }
}

#[test]
fn manual_time_reaches_every_kind_of_timer() {
    bounded(|| {
        let clock = TestClock::new();
        let start = clock.now();
        assert_eq!(clock.now(), start);
        clock.enter(|| {
            assert_eq!(now(), start);
            let ex = LocalExecutor::new();
            let done = Rc::new(RefCell::new(Vec::new()));
            let mut tasks = Vec::new();
            macro_rules! case {
                ($name:literal, $future:expr) => {
                    let done = done.clone();
                    tasks.push(ex.spawn_local(async move {
                        $future;
                        done.borrow_mut().push(($name, now() - start));
                    }));
                };
            }
            case!("sleep", sleep(HOUR).await);
            case!(
                "timeout",
                assert_eq!(timeout(2 * HOUR, pending::<()>()).await, Err(Elapsed))
            );
            case!(
                "timeout_at",
                assert_eq!(
                    timeout_at(start + 3 * HOUR, pending::<()>()).await,
                    Err(Elapsed)
                )
            );
            case!("interval", {
                let mut ticks = Interval::new(4 * HOUR).unwrap();
                assert_eq!(ticks.tick().await, Some(start));
                assert_eq!(ticks.tick().await, Some(start + 4 * HOUR));
            });
            while ex.tick() {}
            assert!(done.borrow().is_empty());
            for (i, name) in ["sleep", "timeout", "timeout_at", "interval"]
                .into_iter()
                .enumerate()
            {
                clock.advance(HOUR - MS);
                while ex.tick() {}
                assert_eq!(done.borrow().len(), i);
                clock.advance(MS);
                while ex.tick() {}
                assert_eq!(done.borrow()[i], (name, (i as u32 + 1) * HOUR));
            }
        });
    });
}

#[test]
fn relative_timeout_counts_time_in_the_first_poll() {
    let clock = TestClock::new();
    clock.enter(|| {
        let mut limited = std::pin::pin!(timeout(
            MS,
            std::future::poll_fn(|_| {
                clock.advance(MS);
                std::task::Poll::<()>::Pending
            })
        ));
        assert_eq!(
            limited
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            std::task::Poll::Ready(Err(Elapsed))
        );
    });
}

#[test]
fn a_fractional_advance_is_not_counted_again_when_parking() {
    bounded(|| {
        let clock = TestClock::new();
        clock.run_until(&LocalExecutor::new(), async {
            let start = now();
            let deadline = start + 17 * MS;
            clock.advance(Duration::from_micros(900));
            assert_eq!(timeout_at(deadline, pending::<()>()).await, Err(Elapsed));
            assert_eq!(now(), deadline);
        });
    });
}

#[test]
fn idle_executor_visits_deadlines_in_order() {
    bounded(|| {
        let clock = TestClock::new();
        let ex = LocalExecutor::new();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let real = Instant::now();
        clock.run_until(&ex, async {
            let start = now();
            let tasks: Vec<_> = [3, 1, 2, 1]
                .into_iter()
                .map(|n| {
                    let seen = seen.clone();
                    ex.spawn_local(async move {
                        sleep(n * HOUR).await;
                        seen.borrow_mut().push((n, now() - start));
                    })
                })
                .collect();
            // A runnable root holds the time back.
            for _ in 0..100 {
                yield_now().await;
                assert_eq!(now(), start);
            }
            for task in tasks {
                task.await.unwrap();
            }
        });
        let expected: Vec<_> = [1, 1, 2, 3].map(|n| (n, n * HOUR)).into();
        assert_eq!(*seen.borrow(), expected);
        assert!(clock.now() >= real + HOUR);
    });
}

#[test]
fn late_ticks_follow_the_policy() {
    bounded(|| {
        for (policy, next) in [
            (MissedTick::Burst, 2),
            (MissedTick::Skip, 4),
            (MissedTick::Delay, 0),
        ] {
            let clock = TestClock::new();
            clock.run_until(&LocalExecutor::new(), async {
                let start = now();
                let mut ticks = Interval::at(start + HOUR, HOUR).unwrap();
                ticks.set_policy(policy);
                let late = 3 * HOUR + HOUR / 2;
                clock.advance(late);
                assert_eq!(ticks.tick().await, Some(start + HOUR));
                let expected = if next == 0 { late + HOUR } else { next * HOUR };
                assert_eq!(ticks.deadline(), Some(start + expected));
            });
        }
    });
}

#[test]
fn clocks_are_independent_and_nest() {
    let (a, b) = (TestClock::new(), TestClock::new());
    a.advance(HOUR);
    b.advance(2 * HOUR);
    a.enter(|| {
        assert_eq!(now(), a.now());
        assert!(catch_unwind(AssertUnwindSafe(|| b.enter(|| {
            assert_eq!(now(), b.now());
            panic!("leave")
        })))
        .is_err());
        assert_eq!(now(), a.now());
        thread::scope(|s| {
            s.spawn(|| assert!(now() < a.now()));
        });
    });
    assert!(now() < a.now());
}

#[test]
fn a_timer_keeps_its_clock_on_other_threads() {
    bounded(|| {
        let clock = TestClock::new();
        let start = clock.now();
        let mut timer = clock.enter(|| Timer::after(HOUR));
        // Polled on a worker without any current test clock.
        let runtime = Runtime::new(1, 8).unwrap();
        let (tx, rx) = oneshot::channel();
        assert!(!poll(&mut timer, Waker::noop()));
        let worker = thread::spawn(move || LocalExecutor::new().run_until(timer));
        let scoped = clock.scope(async move {
            let begin = now();
            let mut timer = std::pin::pin!(sleep(HOUR));
            let mut registered = Some(tx);
            std::future::poll_fn(|cx| {
                let result = timer.as_mut().poll(cx);
                if let Some(tx) = registered.take() {
                    let _ = tx.send(());
                }
                result
            })
            .await;
            now() - begin
        });
        let task = runtime.spawn(scoped);
        let ex = LocalExecutor::new();
        assert!(ex.run_until(rx).is_ok());
        clock.advance(HOUR);
        assert_eq!(worker.join().unwrap(), start + HOUR);
        assert_eq!(ex.run_until(task.unwrap()).unwrap(), HOUR);
    });
}

#[test]
fn expiry_order_and_cancellation_during_expiry() {
    struct Cancel(Mutex<Option<Timer>>);
    impl Wake for Cancel {
        fn wake(self: Arc<Self>) {
            self.0.lock().unwrap().take();
        }
    }
    let clock = TestClock::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let waker = |i| Waker::from(Arc::new(Log(log.clone(), i)));
    clock.enter(|| {
        let mut late = Timer::after(2 * HOUR);
        let mut first = Timer::after(HOUR);
        let mut victim = Timer::after(HOUR);
        let mut last = Timer::after(HOUR);
        assert!(!poll(&mut late, &waker(3)));
        // Its callback drops a timer that is due in the same drain.
        let cancel = Arc::new(Cancel(Mutex::new(None)));
        assert!(!poll(&mut first, &Waker::from(cancel.clone())));
        assert!(!poll(&mut victim, &waker(1)));
        assert!(!poll(&mut last, &waker(2)));
        *cancel.0.lock().unwrap() = Some(victim);
        clock.advance(2 * HOUR);
        assert_eq!(*log.lock().unwrap(), [2, 3]);
        assert!(poll(&mut first, Waker::noop()));
        // Completed timers stay pending until reset.
        assert!(!poll(&mut first, Waker::noop()));
        first.set_after(Duration::ZERO);
        assert!(poll(&mut first, Waker::noop()));
        // Resetting removes the old registration.
        first.set_after(HOUR);
        assert!(!poll(&mut first, &waker(4)));
        first.set_after(2 * HOUR);
        assert!(!clock.advance_to_next());
        assert_eq!(*log.lock().unwrap(), [2, 3]);
    });
}

#[test]
fn a_panicking_waker_does_not_stop_the_drain() {
    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            panic!("hostile waker")
        }
    }
    let clock = TestClock::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    clock.enter(|| {
        let mut a = Timer::after(HOUR);
        let mut b = Timer::after(HOUR);
        assert!(!poll(&mut a, &Waker::from(Arc::new(Hostile))));
        assert!(!poll(&mut b, &Waker::from(Arc::new(Log(log.clone(), 7)))));
        assert!(clock.advance_to_next());
        assert_eq!(*log.lock().unwrap(), [7]);
        assert!(poll(&mut a, Waker::noop()) && poll(&mut b, Waker::noop()));
    });
}

#[test]
fn overflow_leaves_the_clock_usable() {
    let clock = TestClock::new();
    let start = clock.now();
    assert!(catch_unwind(AssertUnwindSafe(|| clock.advance(Duration::MAX))).is_err());
    assert_eq!(clock.now(), start);
    clock.enter(|| {
        let mut never = Timer::after(Duration::MAX);
        assert!(!poll(&mut never, Waker::noop()));
        assert!(!clock.advance_to_next());
    });
    clock.advance(HOUR);
    assert_eq!(clock.now(), start + HOUR);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_hold_keeps_a_socket_wake_ahead_of_virtual_timeout() {
    bounded(|| {
        let clock = TestClock::new();
        clock.run_until(&LocalExecutor::new(), async {
            let start = now();
            let hold = clock.hold_auto_advance();
            let (tx, rx) = std::os::unix::net::UnixDatagram::pair().unwrap();
            let rx = ritsu::io::UnixDatagram::from_std(rx).unwrap();
            let mut byte = [0];
            let mut sent = false;
            let mut read = std::pin::pin!(rx.recv(&mut byte));
            let receive = std::future::poll_fn(|cx| {
                let result = read.as_mut().poll(cx);
                if !sent {
                    assert!(result.is_pending());
                    assert_eq!(tx.send(b"x").unwrap(), 1);
                    sent = true;
                }
                result
            });
            assert_eq!(timeout(HOUR, receive).await.unwrap().unwrap(), 1);
            assert_eq!(now(), start);
            drop(hold);
            sleep(MS).await;
            assert_eq!(now(), start + MS);
        });
    });
}

#[test]
fn a_hold_stops_automatic_time_until_external_work_finishes() {
    bounded(|| {
        let clock = TestClock::new();
        let ex = LocalExecutor::new();
        let start = clock.now();
        let (tx, rx) = oneshot::channel();
        let (go, wait) = mpsc::channel::<()>();
        let hold = clock.hold_auto_advance();
        let remote = clock.clone();
        let worker = thread::spawn(move || {
            wait.recv().unwrap();
            assert_eq!(remote.now(), start);
            assert!(!remote.advance_to_next());
            tx.send(7).unwrap();
            drop(hold);
        });
        let result = clock.run_until(&ex, async {
            let result = timeout(HOUR, async {
                go.send(()).unwrap();
                rx.await
            })
            .await;
            // Finished before the release, so the time has not moved yet.
            assert_eq!(now(), start);
            sleep(HOUR).await;
            result
        });
        assert!(matches!(result, Ok(Ok(7))));
        assert!(clock.now() >= start + HOUR);
        worker.join().unwrap();
    });
}

#[test]
fn releasing_the_last_hold_restarts_a_parked_executor() {
    bounded(|| {
        let clock = TestClock::new();
        let hold = clock.hold_auto_advance();
        let (go, wait) = mpsc::channel::<()>();
        thread::scope(|s| {
            s.spawn(move || {
                wait.recv().unwrap();
                drop(hold);
            });
            clock.run_until(&LocalExecutor::new(), async {
                go.send(()).unwrap();
                sleep(HOUR).await;
            });
        });
    });
}

#[test]
fn a_task_woken_from_outside_can_sleep_while_the_root_waits() {
    bounded(|| {
        let clock = TestClock::new();
        let ex = LocalExecutor::new();
        let (tx, rx) = oneshot::channel();
        let worker = thread::spawn(move || tx.send(()).unwrap());
        let start = clock.now();
        let task = ex.spawn_local(async move {
            rx.await.unwrap();
            sleep(HOUR).await;
        });
        clock.run_until(&ex, async { task.await.unwrap() });
        assert_eq!(clock.now(), start + HOUR);
        worker.join().unwrap();
    });
}

#[test]
fn only_one_executor_moves_the_time() {
    bounded(|| {
        let clock = TestClock::new();
        clock.run_until(&LocalExecutor::new(), async {
            let nested = catch_unwind(AssertUnwindSafe(|| {
                clock.run_until(&LocalExecutor::new(), async {})
            }));
            assert!(nested.is_err());
            // The rejected call must not release the outer claim.
            sleep(HOUR).await;
        });
        // A panic in the root releases the claim.
        let failed = catch_unwind(AssertUnwindSafe(|| {
            clock.run_until(&LocalExecutor::new(), async { panic!("root") })
        }));
        assert!(failed.is_err());
        clock.run_until(&LocalExecutor::new(), sleep(HOUR));
    });
}

#[test]
fn one_resume_wakes_an_existing_timer_without_a_repoll() {
    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
        }
    }

    let clock = TestClock::new();
    let mut timer = clock.enter(|| Timer::after(MS));
    let (tx, rx) = mpsc::channel();
    assert!(!poll(&mut timer, &Waker::from(Arc::new(Signal(tx)))));
    // A second resume or poll could arm the relay and hide a lost wake.
    clock.resume();
    rx.recv_timeout(Duration::from_secs(120)).unwrap();
}

#[test]
fn resumed_time_fires_through_the_timer_thread() {
    bounded(|| {
        let clock = TestClock::new();
        let ex = LocalExecutor::new();
        let start = clock.now();
        clock.enter(|| {
            // Registered while stopped, then again while running.
            let mut early = Timer::after(HOUR);
            assert!(!poll(&mut early, Waker::noop()));
            clock.advance(HOUR - MS);
            clock.resume();
            clock.resume();
            assert_eq!(ex.run_until(early), start + HOUR);
            ex.run_until(sleep(MS));
            assert!(!clock.advance_to_next());

            // Advancing a running clock is a jump too.
            let mut far = Timer::after(24 * HOUR);
            assert!(!poll(&mut far, Waker::noop()));
            clock.advance(24 * HOUR);
            assert!(poll(&mut far, Waker::noop()));

            clock.pause();
            clock.pause();
            let stopped = now();
            thread::sleep(MS);
            assert_eq!(now(), stopped);
        });
        // The automatic mode waits for the real timer while running, and
        // continues by itself after a stop from another thread.
        clock.resume();
        thread::scope(|s| {
            let (go, wait) = mpsc::channel::<()>();
            let remote = &clock;
            s.spawn(move || {
                wait.recv().unwrap();
                remote.pause();
            });
            clock.run_until(&ex, async {
                sleep(MS).await;
                go.send(()).unwrap();
                sleep(24 * HOUR).await;
            });
        });
    });
}

// The clock belongs to no thread, so its timers never wait with a worker.
#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Present core only: exercise two distinct worker-owned timer queues.
#[test]
fn a_test_clock_works_beside_workers_that_own_their_timers() {
    use ritsu::io::IoDriver;
    bounded(|| {
        let ex = LocalExecutor::with_io_driver(IoDriver::Worker);
        assert!(ex.polls_io());
        let clock = TestClock::new();
        let start = clock.now();
        clock.run_until(&ex, async {
            sleep(HOUR).await;
            assert_eq!(timeout(HOUR, pending::<()>()).await, Err(Elapsed));
        });
        assert_eq!(clock.now() - start, 2 * HOUR);

        let runtime = Runtime::builder()
            .workers(2)
            .io_driver(IoDriver::Worker)
            .build()
            .unwrap();
        let spawn = |worker, wait| {
            let clock = clock.clone();
            let job = async move {
                let before = Instant::now();
                clock.scope(sleep(wait)).await;
                let passed = before.elapsed();
                // The same task on the timers of its worker.
                sleep(MS).await;
                passed
            };
            runtime.spawner().spawn_on(worker, job).unwrap()
        };
        let first = spawn(0, HOUR);
        // Complete one virtual deadline before the other worker registers.
        while clock.now() - start < 3 * HOUR {
            clock.advance_to_next();
            thread::yield_now();
        }
        // A late registration needs a clock driver while the joins are pending.
        let late = spawn(1, HOUR);
        clock.run_until(&ex, async {
            first.await.unwrap();
            late.await.unwrap();
        });
        assert_eq!(clock.now() - start, 4 * HOUR);
        // A running clock wakes a worker at normal speed.
        clock.resume();
        let near = spawn(1, 20 * MS);
        assert!(ex.run_until(near).unwrap() >= 20 * MS);
    });
}

#[test]
fn a_dropped_clock_and_timer_release_their_wakers() {
    let clock = TestClock::new();
    let mut timer = clock.enter(|| Timer::after(HOUR));
    let observer = Arc::new(Log(Arc::default(), 0));
    let alive = Arc::downgrade(&observer);
    assert!(!poll(&mut timer, &Waker::from(observer)));
    clock.resume();
    drop(clock);
    assert!(alive.upgrade().is_some());
    drop(timer);
    assert!(alive.upgrade().is_none());
}
