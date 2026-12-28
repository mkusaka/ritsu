//! Children of a supervisor as tasks. From the tests with `add_spawned` in
//! crates/ritsu/tests/supervisor.rs.
use ritsu_core_proto::{
    runtime::{Builder, Runtime},
    source::sleep,
    supervise::{
        add_spawned, CancellationToken, ChildSpec, Failure, Monotonic, Reason, Restart, Supervisor,
    },
};
use std::{
    future::{pending, poll_fn, Future},
    io,
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    task::Poll,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

fn within<T>(runtime: &Runtime, future: impl Future<Output = T>) -> T {
    let (mut future, mut late) = (pin!(future), pin!(sleep(LIMIT)));
    runtime.block_on(poll_fn(|context| {
        if let Poll::Ready(output) = future.as_mut().poll(context) {
            return Poll::Ready(output);
        }
        assert!(late.as_mut().poll(context).is_pending(), "no progress");
        Poll::Pending
    }))
}

fn supervisor(stop: &CancellationToken) -> Supervisor<io::Error, Monotonic> {
    Supervisor::with_clock(stop.clone(), Monotonic::default())
}

fn quick(restart: Restart) -> ChildSpec {
    let mut spec = ChildSpec::new(restart);
    spec.backoff.initial = Duration::from_millis(1);
    spec
}

struct Gone(Arc<AtomicUsize>);
impl Drop for Gone {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

#[test]
fn spawned_children_run_as_tasks_and_report_every_kind_of_failure() {
    let runtime = Builder::new(2).build().unwrap();
    let stop = CancellationToken::new();
    let failures = Arc::new(Mutex::new(Vec::new()));
    let log = failures.clone();
    let group = supervisor(&stop).on_restart(move |_, event| {
        log.lock().unwrap().push(match event.last {
            Ok(()) => "ok".to_owned(),
            Err(Failure::Error(error)) => error.to_string(),
            Err(Failure::Panic(payload)) => format!("panic {:?}", payload.downcast_ref::<&str>()),
            Err(Failure::Aborted) => "aborted".into(),
        });
    });
    let main = std::thread::current().id();
    let mut run = 0;
    add_spawned(
        &group.handle(),
        quick(Restart::OnFailure),
        &runtime.spawner(),
        move |token| {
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
        },
    )
    .unwrap();
    let reports = within(&runtime, group.run());
    assert_eq!(
        *failures.lock().unwrap(),
        ["first", "panic Some(\"second\")"]
    );
    let report = &reports[0].1;
    assert_eq!((report.reason, report.restarts), (Reason::Shutdown, 2));
    assert!(matches!(report.last, Some(Ok(()))));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn spawned_children_are_aborted_after_the_grace_period_and_destroyed_first() {
    let runtime = Builder::new(1).build().unwrap();
    let stop = CancellationToken::new();
    let live = Arc::new(AtomicUsize::new(0));
    let group = supervisor(&stop);
    let mut spec = quick(Restart::OnFailure);
    spec.grace = Some(Duration::from_millis(1));
    let count = live.clone();
    add_spawned(&group.handle(), spec, &runtime.spawner(), move |_| {
        count.fetch_add(1, SeqCst);
        let (guard, end) = (Gone(count.clone()), stop.clone());
        async move {
            let _guard = guard;
            end.cancel();
            pending().await
        }
    })
    .unwrap();
    let reports = within(&runtime, group.run());
    assert!(reports[0].1.aborted);
    assert_eq!(live.load(SeqCst), 0, "destroyed before the report");
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn a_closed_runtime_is_an_error_of_the_child() {
    let (closed, open) = (
        Builder::new(1).build().unwrap(),
        Builder::new(1).build().unwrap(),
    );
    let spawner = closed.spawner();
    closed.shutdown(LIMIT).unwrap();
    let group = supervisor(&CancellationToken::new());
    add_spawned(
        &group.handle(),
        quick(Restart::Never),
        &spawner,
        |_| async { Ok(()) },
    )
    .unwrap();
    let reports = within(&open, group.run());
    assert_eq!(reports[0].1.reason, Reason::Failed);
    assert!(matches!(reports[0].1.last, Some(Err(Failure::Error(_)))));
    open.shutdown(LIMIT).unwrap();
}

#[test]
fn dropping_the_supervisor_cancels_its_tasks() {
    let runtime = Builder::new(2).build().unwrap();
    let group = supervisor(&CancellationToken::new());
    let live = Arc::new(AtomicUsize::new(0));
    let count = live.clone();
    add_spawned(
        &group.handle(),
        quick(Restart::Never),
        &runtime.spawner(),
        move |_| {
            count.fetch_add(1, SeqCst);
            let guard = Gone(count.clone());
            async move {
                let _guard = guard;
                pending().await
            }
        },
    )
    .unwrap();
    let running = runtime.spawn(async move { group.run().await.len() });
    within(&runtime, async {
        while live.load(SeqCst) == 0 {
            sleep(Duration::from_millis(1)).await;
        }
        drop(running);
        while live.load(SeqCst) > 0 {
            sleep(Duration::from_millis(1)).await;
        }
    });
    runtime.shutdown(LIMIT).unwrap();
}
