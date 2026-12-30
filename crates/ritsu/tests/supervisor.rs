#[path = "support/runtimes.rs"]
mod runtimes;
use ritsu::{
    sim::Clock,
    supervisor::{
        supervise, supervise_abortable, ChildId, ChildSpec, Failure, Reason, Report, Restart,
        RestartLimit, Strategy, Supervisor, SupervisorClosed,
    },
    sync::CancellationToken,
    time::{Backoff, Monotonic},
    LocalExecutor,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, ready, Future, Pending},
    pin::Pin,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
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
    let mut spec = ChildSpec::new(restart);
    spec.limit = limit.map(|(max, window)| RestartLimit {
        max,
        window: ns(window),
    });
    spec.backoff = backoff;
    spec.healthy_after = ns(1000);
    spec.grace = None;
    spec.cleanup = None;
    spec
}
const NO_DELAY: Backoff = Backoff::constant(Duration::ZERO);

#[test]
fn shutdown_in_restart_callback_prevents_an_immediate_restart() {
    let stop = CancellationToken::new();
    let group = Supervisor::with_clock(stop.clone(), Clock::default()).on_restart(move |_, _| {
        stop.cancel();
    });
    group.add(spec(Restart::OnFailure, None, NO_DELAY), |_| ready(Err(())));
    let reports = done(poll(&mut Box::pin(group.run())));
    assert_eq!(reports[0].1.reason, Reason::Shutdown);
    assert_eq!(reports[0].1.restarts, 0);
}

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

type Run = Pin<Box<dyn Future<Output = Result<(), &'static str>> + Send>>;
type Reports = Vec<(ChildId, Report<&'static str>)>;

/// Children that log starts (+), stop requests (-) and ends (!). A channel
/// per child makes the current run end with a given result.
#[derive(Clone, Default)]
struct Probe {
    log: Arc<Mutex<Vec<String>>>,
    may_stop: CancellationToken,
}
type Trigger = ritsu::channel::Sender<Result<(), &'static str>>;
impl Probe {
    fn child(
        &self,
        name: char,
    ) -> (
        Trigger,
        impl FnMut(CancellationToken) -> Run + Send + 'static,
    ) {
        let (trigger, ended) = ritsu::channel::unbounded();
        let probe = self.clone();
        let start = move |stop: CancellationToken| -> Run {
            let (probe, ended) = (probe.clone(), ended.clone());
            probe.log('+', name);
            Box::pin(async move {
                let result = ritsu::select! {
                    () = stop.cancelled() => {
                        probe.log('-', name);
                        probe.may_stop.cancelled().await;
                        Ok(())
                    }
                    Ok(result) = ended.recv() => result,
                };
                probe.log('!', name);
                result
            })
        };
        (trigger, start)
    }
    fn log(&self, event: char, name: char) {
        self.log.lock().unwrap().push(format!("{event}{name}"));
    }
    fn taken(&self) -> String {
        std::mem::take(&mut *self.log.lock().unwrap()).join(" ")
    }
}
/// Poll until nothing more can happen at the current virtual time.
fn settle<F: Future>(future: &mut Pin<Box<F>>) -> Option<F::Output> {
    (0..20).find_map(|_| match poll(future) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    })
}
fn reasons(reports: &Reports) -> Vec<Reason> {
    reports.iter().map(|(_, report)| report.reason).collect()
}

#[test]
fn strategies_restart_the_right_siblings_in_order() {
    let cases = [
        (Strategy::OneForOne, "!b", "+b"),
        (Strategy::OneForAll, "!b -c -a !c !a", "+a +b +c"),
        (Strategy::RestForOne, "!b -c !c", "+b +c"),
    ];
    for (strategy, stopped, started) in cases {
        let (clock, probe, stop) = (Clock::default(), Probe::default(), CancellationToken::new());
        probe.may_stop.cancel();
        let group = Supervisor::with_clock(stop.clone(), clock.clone()).strategy(strategy);
        let policy = spec(Restart::OnFailure, None, Backoff::constant(ns(10)));
        let (_a, start) = probe.child('a');
        group.add(policy, start);
        let (b, start) = probe.child('b');
        group.add(policy, start);
        let (_c, start) = probe.child('c');
        group.add(policy, start);
        let mut run = Box::pin(group.run());
        assert!(settle(&mut run).is_none());
        assert_eq!(probe.taken(), "+a +b +c");
        b.try_send(Err("down")).unwrap();
        assert!(settle(&mut run).is_none());
        let mut events: Vec<_> = probe.taken().split(' ').map(String::from).collect();
        let mut expected: Vec<_> = stopped.split(' ').map(String::from).collect();
        // Cancelled siblings run concurrently, so only the set is fixed.
        events.sort_unstable();
        expected.sort_unstable();
        assert_eq!(events, expected, "{strategy:?}");
        clock.advance(9);
        assert!(settle(&mut run).is_none());
        assert_eq!(probe.taken(), "");
        clock.advance(1);
        assert!(settle(&mut run).is_none());
        assert_eq!(probe.taken(), started, "{strategy:?}");
        stop.cancel();
        let reports = settle(&mut run).unwrap();
        assert_eq!(reasons(&reports), [Reason::Shutdown; 3]);
        let restarts: u64 = reports.iter().map(|(_, report)| report.restarts).sum();
        assert_eq!(restarts as usize, started.split(' ').count());
    }
}

#[test]
fn a_group_restart_waits_for_every_member() {
    let (clock, probe, stop) = (Clock::default(), Probe::default(), CancellationToken::new());
    let group = Supervisor::with_clock(stop, clock.clone()).strategy(Strategy::OneForAll);
    let handle = group.handle();
    let policy = spec(Restart::OnFailure, None, Backoff::constant(ns(10)));
    let (a, start) = probe.child('a');
    group.add(policy, start);
    let (_b, start) = probe.child('b');
    let never = spec(Restart::Never, None, NO_DELAY);
    let b = group.add(never, start);
    let mut run = Box::pin(group.run());
    assert!(settle(&mut run).is_none());
    a.try_send(Err("down")).unwrap();
    assert!(settle(&mut run).is_none());
    clock.advance(100);
    assert!(settle(&mut run).is_none());
    // A child added now joins the group.
    let (_c, start) = probe.child('c');
    handle.add(policy, start).unwrap();
    assert!(settle(&mut run).is_none());
    assert_eq!(probe.taken(), "+a +b !a -b", "b is still stopping");
    probe.may_stop.cancel();
    assert!(settle(&mut run).is_none());
    assert_eq!(probe.taken(), "!b +a +c");
    drop(handle);
    a.try_send(Ok(())).unwrap();
    assert!(settle(&mut run).is_none());
    drop(a);
    _c.try_send(Ok(())).unwrap();
    let reports = settle(&mut run).unwrap();
    assert_eq!(reports[0].0, b);
    assert_eq!(
        reasons(&reports),
        [Reason::Stopped, Reason::Completed, Reason::Completed]
    );
}

#[test]
fn giving_up_stops_siblings_after_their_cleanup() {
    let (probe, external) = (Probe::default(), CancellationToken::new());
    let group = Supervisor::new(external.clone());
    let handle = group.handle();
    let (_kept, start) = probe.child('a');
    let survivor = group.add(ChildSpec::new(Restart::Always), start);
    let once = ChildSpec::new(Restart::Never);
    let finished = group.add(once, |_| ready(Ok(())));
    let (trigger, start) = probe.child('c');
    let broken = group.add(once, start);
    let mut run = Box::pin(group.run());
    assert!(settle(&mut run).is_none());
    trigger.try_send(Err("broken")).unwrap();
    assert!(settle(&mut run).is_none(), "the survivor is cleaning up");
    assert_eq!(probe.taken(), "+a +c !c -a");
    assert_eq!(
        handle.add(once, |_| ready(Ok(()))),
        Err(SupervisorClosed),
        "a closing supervisor accepts nothing"
    );
    probe.may_stop.cancel();
    let reports = settle(&mut run).unwrap();
    let order: Vec<_> = reports.iter().map(|(id, r)| (*id, r.reason)).collect();
    assert_eq!(
        order,
        [
            (finished, Reason::Completed),
            (broken, Reason::Failed),
            (survivor, Reason::Shutdown)
        ]
    );
    assert!(!external.is_cancelled());
}

#[test]
fn a_handle_adds_children_and_keeps_the_supervisor_alive() {
    let stop = CancellationToken::new();
    let group = Supervisor::<&str>::new(stop.clone());
    let handle = group.handle();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let mut run = Box::pin(group.run_with(move |id, report| {
        log.borrow_mut().push((id, report.reason));
    }));
    assert!(settle(&mut run).is_none(), "no children yet");
    let once = ChildSpec::new(Restart::Never);
    // A child can add siblings, through a clone that ends with the child.
    let inner = handle.clone();
    let parent = handle
        .add(once, move |_| {
            inner.add(once, |_| ready(Ok(()))).unwrap();
            ready(Ok(()))
        })
        .unwrap();
    assert!(settle(&mut run).is_none());
    assert_eq!(seen.borrow().len(), 2);
    assert_eq!(seen.borrow()[0], (parent, Reason::Completed));
    drop(handle);
    assert!(settle(&mut run).is_some());

    // A child that is still queued at shutdown is reported, not started.
    let group = Supervisor::<&str>::new(stop.clone());
    group.add(once, |_| -> std::future::Ready<Result<(), &str>> {
        unreachable!("started after shutdown")
    });
    stop.cancel();
    let reports = settle(&mut Box::pin(group.run())).unwrap();
    assert_eq!(reasons(&reports), [Reason::Shutdown]);
    assert!(reports[0].1.last.is_none());
}

#[test]
fn grace_periods_abort_stuck_children() {
    let (clock, stop) = (Clock::default(), CancellationToken::new());
    let mut policy = spec(Restart::Always, None, NO_DELAY);
    policy.grace = Some(ns(10));
    let group = Supervisor::with_clock(stop.clone(), clock.clone());
    // Ends in time, needs its hook, has no hook, has a broken hook.
    group.add(policy, |token| async move {
        token.cancelled().await;
        Ok(())
    });
    let hooks = Arc::new(AtomicUsize::new(0));
    let count = hooks.clone();
    group.add_abortable(policy, move |_| {
        let (count, kill) = (count.clone(), CancellationToken::new());
        let killed = kill.clone();
        let child = async move {
            killed.cancelled().await;
            Err("killed")
        };
        (child, move || {
            count.fetch_add(1, Ordering::SeqCst);
            kill.cancel();
        })
    });
    group.add(policy, |_| pending());
    group.add_abortable(policy, |_| (pending(), || panic!("hook")));
    let mut run = Box::pin(group.run());
    assert!(settle(&mut run).is_none());
    clock.advance(1000);
    assert!(settle(&mut run).is_none());
    stop.cancel();
    assert!(settle(&mut run).is_none());
    clock.advance(9);
    assert!(settle(&mut run).is_none());
    assert_eq!(hooks.load(Ordering::SeqCst), 0);
    clock.advance(1);
    let mut reports = settle(&mut run).unwrap();
    reports.sort_by_key(|(id, _)| *id);
    assert_eq!(hooks.load(Ordering::SeqCst), 1);
    assert_eq!(reasons(&reports), [Reason::Shutdown; 4]);
    let last: Vec<_> = reports.iter().map(|(_, r)| (r.aborted, &r.last)).collect();
    assert!(matches!(last[0], (false, Some(Ok(())))));
    assert!(matches!(
        last[1],
        (true, Some(Err(Failure::Error("killed"))))
    ));
    assert!(matches!(last[2], (true, Some(Err(Failure::Aborted)))));
    assert!(matches!(last[3], (true, Some(Err(Failure::Panic(_))))));

    // The single-child form follows the same rules.
    let stop = CancellationToken::new();
    let kill = CancellationToken::new();
    let mut child = Box::pin(supervise_abortable(
        policy,
        clock.clone(),
        stop.clone(),
        |_| {
            let killed = kill.clone();
            let hook = kill.clone();
            let child = async move {
                killed.cancelled().await;
                Err::<(), _>("killed")
            };
            (child, move || {
                hook.cancel();
            })
        },
    ));
    assert!(poll(&mut child).is_pending());
    stop.cancel();
    assert!(poll(&mut child).is_pending());
    clock.advance(10);
    let report = done(poll(&mut child));
    assert!(report.aborted);
    assert!(matches!(report.last, Some(Err(Failure::Error("killed")))));
}

/// A child whose abort hook has no effect, like a task that blocks its worker.
fn stubborn(_: CancellationToken) -> (Pending<Result<(), &'static str>>, fn()) {
    (pending(), || ())
}

#[test]
fn a_slow_child_is_awaited_after_its_abort_however_short_the_grace_period() {
    for cleanup in [Some(ns(1000)), None] {
        let (clock, stop) = (Clock::default(), CancellationToken::new());
        let mut policy = spec(Restart::Always, None, NO_DELAY);
        policy.grace = Some(ns(1));
        policy.cleanup = cleanup;
        let group = Supervisor::with_clock(stop.clone(), clock.clone());
        // Notices its abort, then a busy machine delays the end.
        let end = CancellationToken::new();
        let ended = end.clone();
        group.add_abortable(policy, move |_| {
            let ended = ended.clone();
            let child = async move {
                ended.cancelled().await;
                Err("aborted")
            };
            (child, || ())
        });
        let mut group = Box::pin(group.run());
        assert!(settle(&mut group).is_none());
        stop.cancel();
        for passed in [1, 999] {
            assert!(settle(&mut group).is_none());
            clock.advance(passed);
        }
        assert!(settle(&mut group).is_none(), "left behind");
        end.cancel();
        let reports = settle(&mut group).unwrap();
        assert!(reports[0].1.aborted);
        let last = &reports[0].1.last;
        assert!(matches!(last, Some(Err(Failure::Error("aborted")))));
    }
}

#[test]
fn a_shutdown_leaves_an_aborted_child_behind_after_the_cleanup() {
    let (clock, stop) = (Clock::default(), CancellationToken::new());
    let mut policy = spec(Restart::Always, None, NO_DELAY);
    policy.grace = Some(ns(10));
    policy.cleanup = Some(ns(20));
    let group = Supervisor::with_clock(stop.clone(), clock.clone());
    group.add_abortable(policy, stubborn);
    let mut group = Box::pin(group.run());
    let one = supervise_abortable(policy, clock.clone(), stop.clone(), stubborn);
    let mut one = Box::pin(one);
    assert!(settle(&mut group).is_none() && poll(&mut one).is_pending());
    stop.cancel();
    for passed in [10, 19] {
        assert!(settle(&mut group).is_none() && poll(&mut one).is_pending());
        clock.advance(passed);
    }
    assert!(settle(&mut group).is_none() && poll(&mut one).is_pending());
    clock.advance(1);
    let reports = settle(&mut group).unwrap();
    for report in [&reports[0].1, &done(poll(&mut one))] {
        assert_eq!((report.reason, report.aborted), (Reason::Shutdown, true));
        assert!(matches!(report.last, Some(Err(Failure::Aborted))));
    }
}

#[test]
fn a_group_restart_waits_for_an_aborted_child_until_the_shutdown() {
    let (clock, stop) = (Clock::default(), CancellationToken::new());
    let mut policy = spec(Restart::Always, None, NO_DELAY);
    policy.grace = Some(ns(10));
    policy.cleanup = Some(ns(10));
    let group = Supervisor::with_clock(stop.clone(), clock.clone()).strategy(Strategy::OneForAll);
    let starts = Arc::new(AtomicUsize::new(0));
    let count = starts.clone();
    group.add_abortable(policy, stubborn);
    // Its end restarts the group.
    let fail = CancellationToken::new();
    let failing = fail.clone();
    group.add(policy, move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        let failing = failing.clone();
        async move {
            failing.cancelled().await;
            Err("failed")
        }
    });
    let mut run = Box::pin(group.run());
    assert!(settle(&mut run).is_none());
    fail.cancel();
    assert!(settle(&mut run).is_none());
    clock.advance(1000);
    assert!(settle(&mut run).is_none());
    clock.advance(1000);
    assert!(settle(&mut run).is_none());
    assert_eq!(starts.load(Ordering::SeqCst), 1, "runs overlap");
    stop.cancel();
    assert!(settle(&mut run).is_none());
    clock.advance(10);
    assert_eq!(settle(&mut run).unwrap().len(), 2);
}

#[test]
fn dropping_a_running_supervisor_cancels_and_drops() {
    struct Note(Arc<Mutex<Vec<(usize, bool)>>>, usize, CancellationToken);
    impl Drop for Note {
        fn drop(&mut self) {
            let entry = (self.1, self.2.is_cancelled());
            self.0.lock().unwrap().push(entry);
        }
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let group = Supervisor::<()>::new(CancellationToken::new());
    for id in 0..2 {
        let log = log.clone();
        group.add(ChildSpec::new(Restart::Always), move |token| {
            let note = Note(log.clone(), id, token);
            async move {
                let _note = note;
                pending().await
            }
        });
    }
    let mut run = Box::pin(group.run());
    assert!(settle(&mut run).is_none());
    drop(run);
    assert_eq!(*log.lock().unwrap(), [(0, true), (1, true)]);
}

// These three cases use the process timer instead of the simulated
// clock. Join the timer after each case without racing a peer's timeout.
static REAL_TIME: Mutex<()> = Mutex::new(());

// These tests need one grace expiry and the task's abort acknowledgement.
// Advancing real time twice can abandon the result before a worker reports
// it. Only the stubborn child has a deadline. Register its timer, advance
// through the first deadline and keep the second pending. The outer timeout
// stays on the real clock to detect a missing acknowledgement.
#[derive(Clone, Default)]
struct OneGrace(Clock);

impl ritsu::time::Clock for OneGrace {
    type Sleep = ritsu::sim::Sleep;

    fn now(&self) -> Duration {
        ritsu::time::Clock::now(&self.0)
    }

    fn sleep_until(&self, deadline: Duration) -> Self::Sleep {
        let timer = ritsu::time::Clock::sleep_until(&self.0, deadline);
        if deadline == ns(1) && self.0.now() == 0 {
            self.0.advance(1);
        }
        timer
    }
}

#[test]
fn runtime_children_restart_and_drain() {
    let _timer = REAL_TIME.lock().unwrap();
    const CHILDREN: usize = 4;
    let rt = runtimes::new(2, 16).unwrap();
    let stop = CancellationToken::new();
    let starts = Arc::new(AtomicUsize::new(0));
    let live = Arc::new(AtomicUsize::new(0));
    let group = Supervisor::<&'static str, _>::with_clock(stop.clone(), OneGrace::default());
    for child in 0..CHILDREN {
        let mut policy = ChildSpec::new(Restart::OnFailure);
        policy.backoff = NO_DELAY;
        policy.grace = (child == 0).then_some(ns(1));
        let (spawner, starts, live) = (rt.spawner(), starts.clone(), live.clone());
        let mut run = 0;
        group.add_abortable(policy, move |token| {
            run += 1;
            let (starts, live, run) = (starts.clone(), live.clone(), run);
            let task = spawner
                .spawn(async move {
                    starts.fetch_add(1, Ordering::SeqCst);
                    if run < 3 {
                        return Err("crash");
                    }
                    live.fetch_add(1, Ordering::SeqCst);
                    let _live = Live(live);
                    token.cancelled().await;
                    if child == 0 {
                        // Ignores shutdown. Only an abort ends it.
                        pending::<()>().await;
                    }
                    Ok(())
                })
                .unwrap();
            let abort = task.abort_handle();
            let wait = async move { task.await.unwrap_or(Err("aborted")) };
            (wait, move || {
                abort.abort();
            })
        });
    }
    let manager = rt.spawn(group.run()).unwrap();
    struct Live(Arc<AtomicUsize>);
    impl Drop for Live {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let watched = live.clone();
    let reports = LocalExecutor::new()
        .run_until(ritsu::time::timeout(Duration::from_secs(30), async move {
            while watched.load(Ordering::SeqCst) < CHILDREN {
                ritsu::time::sleep(Duration::from_millis(1)).await;
            }
            stop.cancel();
            manager.await.ok().unwrap()
        }))
        .unwrap();
    assert_eq!(live.load(Ordering::SeqCst), 0, "every child was awaited");
    assert_eq!(starts.load(Ordering::SeqCst), 3 * CHILDREN);
    for (_, report) in &reports {
        assert_eq!((report.reason, report.restarts), (Reason::Shutdown, 2));
    }
    let stuck = |(_, report): &&(_, Report<&str>)| {
        report.aborted && matches!(report.last, Some(Err(Failure::Error("aborted"))))
    };
    assert_eq!(reports.iter().filter(stuck).count(), 1);
    rt.shutdown();
    // Miri reports a timer thread that outlives the process.
    ritsu::internal::shutdown_idle_timer().unwrap();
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

#[test]
fn a_child_that_always_fails_leaves_its_siblings_alone_by_default() {
    let clock = Clock::default();
    let stop = CancellationToken::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let group = Supervisor::with_clock(stop.clone(), clock.clone()).on_restart(move |id, event| {
        assert!(matches!(event.last, Err(Failure::Error("broken"))));
        log.lock().unwrap().push((id, event.restarts, event.delay));
    });
    let policy = ChildSpec::new(Restart::OnFailure);
    let broken = group.add(policy, |_| ready(Err("broken")));
    let healthy = group.add(policy, |token| async move {
        token.cancelled().await;
        Ok(())
    });
    let mut run = Box::pin(group.run());
    for _ in 0..200 {
        assert!(poll(&mut run).is_pending());
        clock.advance(10_000_000_000);
    }
    assert!(poll(&mut run).is_pending());
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(seen.len() >= 200, "{}", seen.len());
    for (n, event) in seen.iter().enumerate() {
        let delay = Duration::from_millis(100 << n.min(7)).min(Duration::from_secs(10));
        assert_eq!(*event, (broken, n as u64, delay));
    }
    stop.cancel();
    let reports = done(poll(&mut run));
    let reason = |id| reports.iter().find(|r| r.0 == id).unwrap().1.reason;
    assert_eq!(reason(broken), Reason::Shutdown);
    assert_eq!(reason(healthy), Reason::Shutdown);
}

#[test]
fn a_child_that_ignores_its_token_holds_nothing_up_for_ever_by_default() {
    const HOUR: u64 = 3_600_000_000_000;
    // An HTTP server with the default settings needs this long to end.
    const SERVER: u64 = 35_000_000_000;
    for shutdown in [false, true] {
        let (clock, stop) = (Clock::default(), CancellationToken::new());
        let group =
            Supervisor::with_clock(stop.clone(), clock.clone()).strategy(Strategy::OneForAll);
        let starts = Arc::new(AtomicUsize::new(0));
        let count = starts.clone();
        group.add(ChildSpec::new(Restart::Always), move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            pending()
        });
        let fail = CancellationToken::new();
        let failing = fail.clone();
        group.add(ChildSpec::new(Restart::OnFailure), move |token| {
            let failing = failing.clone();
            async move {
                match ritsu::future::either(failing.cancelled(), token.cancelled()).await {
                    ritsu::future::Either::Left(()) => Err("failed"),
                    ritsu::future::Either::Right(()) => Ok(()),
                }
            }
        });
        let mut run = Box::pin(group.run());
        assert!(settle(&mut run).is_none());
        if shutdown { &stop } else { &fail }.cancel();
        assert!(settle(&mut run).is_none());
        clock.advance(SERVER);
        assert!(settle(&mut run).is_none());
        assert_eq!(starts.load(Ordering::SeqCst), 1, "cut off too early");
        clock.advance(HOUR);
        let ended = settle(&mut run);
        if shutdown {
            let reports = ended.expect("the shutdown still waits");
            assert!(reports.iter().any(|(_, report)| report.aborted));
        } else {
            clock.advance(HOUR);
            assert!(settle(&mut run).is_none());
            assert!(starts.load(Ordering::SeqCst) > 1, "the group still waits");
        }
    }
}

#[test]
fn an_explicit_limit_still_stops_the_group() {
    let clock = Clock::default();
    let group = Supervisor::with_clock(CancellationToken::new(), clock.clone());
    let mut policy = ChildSpec::new(Restart::OnFailure).give_up_after(3, Duration::from_secs(1));
    policy.backoff = NO_DELAY;
    let broken = group.add(policy, |_| ready(Err(())));
    group.add(ChildSpec::new(Restart::OnFailure), |token| async move {
        token.cancelled().await;
        Ok(())
    });
    let reports = LocalExecutor::new().run_until(group.run());
    assert_eq!(reports[0].0, broken);
    assert_eq!(reports[0].1.reason, Reason::Exhausted);
    assert_eq!(reports[1].1.reason, Reason::Shutdown);
}

#[test]
fn spawned_children_run_as_tasks_and_report_every_kind_of_failure() {
    use std::io;
    let _timer = REAL_TIME.lock().unwrap();
    let runtime = runtimes::new(2, 8).unwrap();
    let stop = CancellationToken::new();
    let failures = Arc::new(Mutex::new(Vec::new()));
    let log = failures.clone();
    let group = Supervisor::<io::Error>::new(stop.clone()).on_restart(move |_, event| {
        log.lock().unwrap().push(match event.last {
            Ok(()) => "ok".to_owned(),
            Err(Failure::Error(error)) => error.to_string(),
            Err(Failure::Panic(payload)) => format!("panic {:?}", payload.downcast_ref::<&str>()),
            Err(Failure::Aborted) => "aborted".into(),
        });
    });
    let main = std::thread::current().id();
    let mut policy = ChildSpec::new(Restart::OnFailure);
    policy.backoff = NO_DELAY;
    let mut run = 0;
    group.add_spawned(policy, &runtime.spawner(), move |token| {
        run += 1;
        let (run, end) = (run, stop.clone());
        async move {
            assert_ne!(std::thread::current().id(), main);
            match run {
                1 => return Err(io::Error::other("first")),
                2 => panic!("second"),
                _ => {
                    end.cancel();
                    token.cancelled().await;
                }
            }
            Ok(())
        }
    });
    let reports = LocalExecutor::new()
        .run_until(ritsu::time::timeout(Duration::from_secs(60), group.run()))
        .unwrap();
    assert_eq!(
        *failures.lock().unwrap(),
        ["first", "panic Some(\"second\")"]
    );
    assert_eq!(
        (reports[0].1.reason, reports[0].1.restarts),
        (Reason::Shutdown, 2)
    );
    assert!(matches!(reports[0].1.last, Some(Ok(()))));
    runtime.shutdown();
    ritsu::internal::shutdown_idle_timer().unwrap();
}

#[test]
fn spawned_children_are_aborted_after_the_grace_period_and_destroyed_first() {
    use std::io;
    let _timer = REAL_TIME.lock().unwrap();
    struct Gone(Arc<AtomicUsize>);
    impl Drop for Gone {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let runtime = runtimes::new(1, 4).unwrap();
    let stop = CancellationToken::new();
    let gone = Arc::new(AtomicUsize::new(0));
    let mut policy = ChildSpec::new(Restart::OnFailure);
    policy.grace = Some(ns(1));
    let group = Supervisor::<io::Error, _>::with_clock(stop.clone(), OneGrace::default());
    let (count, end) = (gone.clone(), stop.clone());
    group.add_spawned(policy, &runtime.spawner(), move |_| {
        let (guard, end) = (Gone(count.clone()), end.clone());
        async move {
            let _guard = guard;
            end.cancel();
            pending().await
        }
    });
    let ex = LocalExecutor::new();
    let limit = Duration::from_secs(60);
    let reports = ex
        .run_until(ritsu::time::timeout(limit, group.run()))
        .unwrap();
    assert!(reports[0].1.aborted);
    assert_eq!(gone.load(Ordering::SeqCst), 1);

    // A closed runtime is an error of the child, not a panic.
    let spawner = runtime.spawner();
    runtime.shutdown();
    let group = Supervisor::<io::Error>::new(CancellationToken::new());
    group.add_spawned(ChildSpec::new(Restart::Never), &spawner, |_| ready(Ok(())));
    let reports = ex
        .run_until(ritsu::time::timeout(limit, group.run()))
        .unwrap();
    assert_eq!(reports[0].1.reason, Reason::Failed);
    assert!(matches!(reports[0].1.last, Some(Err(Failure::Error(_)))));
    ritsu::internal::shutdown_idle_timer().unwrap();
}
