use ritsu::{
    sim::Clock,
    supervisor::{
        supervise, BoxChild, ChildSpec, Failure, Reason, Report, Restart, RestartLimit, Supervisor,
    },
    sync::CancellationToken,
    time::{Backoff, Monotonic},
    LocalExecutor, Runtime,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, ready, Future},
    pin::Pin,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

const fn ns(n: u64) -> Duration {
    Duration::from_nanos(n)
}
fn poll<F: Future>(future: &mut Pin<Box<F>>) -> Poll<F::Output> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}
fn done<T>(polled: Poll<T>) -> T {
    match polled {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("still pending"),
    }
}
fn spec(restart: Restart, limit: Option<(u32, u64)>, backoff: Backoff) -> ChildSpec {
    ChildSpec {
        restart,
        limit: limit.map(|(max, window)| RestartLimit {
            max,
            window: ns(window),
        }),
        backoff,
        healthy_after: ns(1000),
    }
}
const NO_DELAY: Backoff = Backoff::constant(Duration::ZERO);

#[test]
fn policies_decide_after_each_result() {
    let cases = [
        (Restart::Never, Ok(()), 1, Reason::Completed),
        (Restart::Never, Err(()), 1, Reason::Failed),
        (Restart::OnFailure, Ok(()), 1, Reason::Completed),
        (Restart::OnFailure, Err(()), 4, Reason::Exhausted),
        (Restart::Always, Ok(()), 4, Reason::Exhausted),
        (Restart::Always, Err(()), 4, Reason::Exhausted),
    ];
    for (restart, result, runs, reason) in cases {
        let started = Cell::new(0);
        let report = LocalExecutor::new().run_until(supervise(
            spec(restart, Some((3, 100)), NO_DELAY),
            Clock::default(),
            CancellationToken::new(),
            |_| {
                started.set(started.get() + 1);
                ready(result)
            },
        ));
        assert_eq!(
            (started.get(), report.reason),
            (runs, reason),
            "{restart:?}"
        );
        assert_eq!(report.restarts, runs - 1);
        assert_eq!(report.last.unwrap().is_err(), result.is_err());
    }
}

#[test]
fn backoff_grows_caps_and_resets() {
    let clock = Clock::default();
    let starts = RefCell::new(Vec::new());
    let backoff = Backoff::exponential(ns(10), ns(35));
    let mut child = Box::pin(supervise(
        spec(Restart::Always, None, backoff),
        clock.clone(),
        CancellationToken::new(),
        |_| {
            starts.borrow_mut().push(clock.now());
            let run = starts.borrow().len();
            let wait = (run == 5).then(|| clock.sleep(1000));
            async move {
                if let Some(wait) = wait {
                    wait.await;
                }
                Err::<(), _>(())
            }
        },
    ));
    for _ in 0..1200 {
        assert!(poll(&mut child).is_pending());
        clock.advance(1);
    }
    // Delays 10, 20, 35, 35, then a healthy run and 10 again.
    assert_eq!(starts.borrow()[..6], [0, 10, 30, 65, 100, 1110]);
}

#[test]
fn old_restarts_leave_the_window() {
    let clock = Clock::default();
    let mut child = Box::pin(supervise(
        spec(Restart::OnFailure, Some((2, 25)), Backoff::constant(ns(10))),
        clock.clone(),
        CancellationToken::new(),
        |_| ready(Err::<(), _>("down")),
    ));
    // Failures at 0, 10, 20. The third is within 25 of the first two.
    for _ in 0..20 {
        assert!(poll(&mut child).is_pending());
        clock.advance(1);
    }
    let report = done(poll(&mut child));
    assert_eq!((report.reason, report.restarts), (Reason::Exhausted, 2));
    let mut slow = Box::pin(supervise(
        spec(Restart::OnFailure, Some((2, 20)), Backoff::constant(ns(10))),
        clock.clone(),
        CancellationToken::new(),
        |_| ready(Err::<(), _>("down")),
    ));
    for _ in 0..500 {
        assert!(poll(&mut slow).is_pending());
        clock.advance(1);
    }
}

#[test]
fn panics_are_failures() {
    // Completes, then panics when the finished future is destroyed.
    struct Bomb;
    impl Future for Bomb {
        type Output = Result<(), ()>;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
            Poll::Ready(Ok(()))
        }
    }
    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("drop");
        }
    }
    type Child = Pin<Box<dyn Future<Output = Result<(), ()>>>>;
    let runs = Cell::new(0);
    let policy = spec(Restart::OnFailure, Some((9, 1_000_000_000_000)), NO_DELAY);
    let stop = CancellationToken::new();
    let report = LocalExecutor::new().run_until(supervise(policy, Monotonic::new(), stop, |_| {
        runs.set(runs.get() + 1);
        let run = runs.get();
        assert_ne!(run, 1, "start");
        if run == 3 {
            return Box::pin(Bomb) as Child;
        }
        Box::pin(async move {
            assert_ne!(run, 2, "poll");
            Ok(())
        })
    }));
    assert_eq!((report.reason, report.restarts), (Reason::Completed, 3));
    let once = spec(Restart::Never, None, NO_DELAY);
    let stop = CancellationToken::new();
    let report =
        LocalExecutor::new().run_until(supervise(once, Monotonic::new(), stop, |_| async {
            if true {
                panic!("payload");
            }
            Ok::<_, ()>(())
        }));
    let Some(Err(Failure::Panic(payload))) = report.last else {
        panic!("lost the payload");
    };
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"payload"));
}

#[test]
fn shutdown_waits_for_the_child_and_skips_delays() {
    let clock = Clock::default();
    let stop = CancellationToken::new();
    let finish = CancellationToken::new();
    let policy = spec(Restart::Always, None, Backoff::constant(ns(10)));
    let mut child = Box::pin(supervise(policy, clock.clone(), stop.clone(), |token| {
        let finish = finish.clone();
        async move {
            token.cancelled().await;
            finish.cancelled().await;
            Err::<(), _>("late")
        }
    }));
    assert!(poll(&mut child).is_pending());
    stop.cancel();
    assert!(
        poll(&mut child).is_pending(),
        "the child is still cleaning up"
    );
    finish.cancel();
    let report = done(poll(&mut child));
    assert_eq!((report.reason, report.restarts), (Reason::Shutdown, 0));
    assert!(matches!(report.last, Some(Err(Failure::Error("late")))));

    let stop = CancellationToken::new();
    let mut delayed = Box::pin(supervise(policy, clock, stop.clone(), |_| {
        ready(Err::<(), _>(()))
    }));
    assert!(poll(&mut delayed).is_pending());
    stop.cancel();
    assert_eq!(done(poll(&mut delayed)).reason, Reason::Shutdown);
    let mut unused = Box::pin(supervise(policy, Clock::default(), stop, |_| {
        ready(Err::<(), _>(()))
    }));
    assert!(done(poll(&mut unused)).last.is_none());
}

#[test]
fn giving_up_stops_siblings_after_their_cleanup() {
    let external = CancellationToken::new();
    let mut group: Supervisor<Pin<Box<dyn Future<Output = Report<&str>>>>> =
        Supervisor::new(external.clone());
    let cleaned = Rc::new(Cell::new(false));
    let flag = cleaned.clone();
    let policy = ChildSpec::new(Restart::Always);
    let survivor = group.add(Box::pin(supervise(
        policy,
        Monotonic::new(),
        group.token(),
        move |token| {
            let flag = flag.clone();
            async move {
                token.cancelled().await;
                ritsu::coop::yield_now().await;
                flag.set(true);
                Ok(())
            }
        },
    )));
    let once = ChildSpec::new(Restart::Never);
    let finished = group.add(Box::pin(supervise(
        once,
        Monotonic::new(),
        group.token(),
        |_| ready(Ok(())),
    )));
    let broken = group.add(Box::pin(supervise(
        once,
        Monotonic::new(),
        group.token(),
        |_| async {
            ritsu::coop::yield_now().await;
            Err("broken")
        },
    )));
    let reports = LocalExecutor::new().run_until(group.run());
    let order: Vec<_> = reports.iter().map(|(k, r)| (*k, r.reason)).collect();
    assert_eq!(
        order,
        [
            (finished, Reason::Completed),
            (broken, Reason::Failed),
            (survivor, Reason::Shutdown)
        ]
    );
    assert!(cleaned.get());
    assert!(!external.is_cancelled());
}

#[test]
fn dropping_a_running_supervisor_cancels_and_drops() {
    struct Note(Rc<RefCell<Vec<(usize, bool)>>>, usize, CancellationToken);
    impl Drop for Note {
        fn drop(&mut self) {
            let entry = (self.1, self.2.is_cancelled());
            self.0.borrow_mut().push(entry);
        }
    }
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut group = Supervisor::new(CancellationToken::new());
    for id in 0..2 {
        let (log, token) = (log.clone(), group.token());
        group.add(supervise(
            ChildSpec::new(Restart::Always),
            Clock::default(),
            token,
            move |token| {
                let note = Note(log.clone(), id, token);
                async move {
                    let _note = note;
                    pending::<Result<(), ()>>().await
                }
            },
        ));
    }
    let mut run = Box::pin(group.run());
    assert!(poll(&mut run).is_pending());
    drop(run);
    assert_eq!(*log.borrow(), [(0, true), (1, true)]);
}

#[test]
fn runtime_children_restart_and_drain() {
    const CHILDREN: usize = 4;
    let rt = Runtime::with_work_stealing(2, 16).unwrap();
    let stop = CancellationToken::new();
    let starts = Arc::new(AtomicUsize::new(0));
    let live = Arc::new(AtomicUsize::new(0));
    let mut group: Supervisor<BoxChild<'static, &'static str>> = Supervisor::new(stop.clone());
    let policy = ChildSpec {
        backoff: NO_DELAY,
        ..ChildSpec::new(Restart::OnFailure)
    };
    for _ in 0..CHILDREN {
        let (spawner, starts, live) = (rt.spawner(), starts.clone(), live.clone());
        let mut run = 0;
        group.add(Box::pin(supervise(
            policy,
            Monotonic::new(),
            group.token(),
            move |token| {
                run += 1;
                let (starts, live, run) = (starts.clone(), live.clone(), run);
                let task = spawner.spawn(async move {
                    starts.fetch_add(1, Ordering::SeqCst);
                    if run < 3 {
                        return Err("crash");
                    }
                    live.fetch_add(1, Ordering::SeqCst);
                    token.cancelled().await;
                    live.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                });
                async move {
                    let Ok(task) = task else {
                        return Err("rejected");
                    };
                    task.await.unwrap_or(Err("lost"))
                }
            },
        )));
    }
    let manager = rt.spawn(group.run()).unwrap();
    let watched = live.clone();
    let reports = LocalExecutor::new()
        .run_until(ritsu::io::timeout(Duration::from_secs(30), async move {
            while watched.load(Ordering::SeqCst) < CHILDREN {
                ritsu::io::sleep(Duration::from_millis(1)).await;
            }
            stop.cancel();
            manager.await.ok().unwrap()
        }))
        .unwrap();
    assert_eq!(live.load(Ordering::SeqCst), 0, "every child was awaited");
    assert_eq!(starts.load(Ordering::SeqCst), 3 * CHILDREN);
    for (_, report) in reports {
        assert_eq!((report.reason, report.restarts), (Reason::Shutdown, 2));
    }
    rt.shutdown();
    // Miri reports a timer thread that outlives the process.
    ritsu::io::shutdown_idle_timer().unwrap();
}

#[test]
fn backoff_saturates() {
    let backoff = Backoff::exponential(ns(3), Duration::MAX);
    assert_eq!(backoff.delay(0), ns(3));
    assert_eq!(backoff.delay(4), ns(48));
    let seconds = (3u128 << 70) / 1_000_000_000;
    assert_eq!(backoff.delay(70), Duration::from_secs(seconds as u64));
    assert_eq!(backoff.delay(u32::MAX), Duration::from_secs(u64::MAX));
    let capped = Backoff::exponential(ns(3), ns(20));
    assert_eq!(capped.delay(u32::MAX), ns(20));
    assert_eq!(Backoff::constant(ns(7)).delay(u32::MAX), ns(7));
    assert_eq!(NO_DELAY.delay(9), Duration::ZERO);
}

#[test]
fn a_payload_that_panics_on_drop_is_contained() {
    struct Hostile;
    impl Drop for Hostile {
        fn drop(&mut self) {
            panic!("payload drop");
        }
    }
    // Panics with a hostile payload, or fails with a hostile error and then
    // panics when it is destroyed.
    struct Child(u32);
    impl Future for Child {
        type Output = Result<(), Hostile>;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
            match self.0 {
                1 => std::panic::panic_any(Hostile),
                2 => Poll::Ready(Err(Hostile)),
                _ => Poll::Ready(Ok(())),
            }
        }
    }
    impl Drop for Child {
        fn drop(&mut self) {
            if self.0 == 2 {
                panic!("child drop");
            }
        }
    }
    let mut run = 0;
    let report = LocalExecutor::new().run_until(supervise(
        spec(Restart::OnFailure, Some((9, 1_000_000_000_000)), NO_DELAY),
        Monotonic::new(),
        CancellationToken::new(),
        |_| {
            run += 1;
            Child(run)
        },
    ));
    assert_eq!((report.reason, report.restarts), (Reason::Completed, 2));
}
