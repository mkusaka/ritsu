//! Scopes with real workers and blocking threads. The order of waiting calls is specified in
//! room_check.rs.
use ritsu_core_proto::{
    room::{NoRoom, Room},
    runtime::{self, Builder, Runtime, Spawner},
    scope::{BlockError, Limits, Scope},
    source::sleep,
    task::JoinError,
};
use std::{
    future::{pending, Future},
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(60);

fn runtime(workers: usize) -> Runtime {
    Builder::new(workers).build().unwrap()
}

/// Ends the process instead of waiting forever for a lost wake.
fn within<T>(test: impl FnOnce() -> T) -> T {
    let (ended, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress within {LIMIT:?}");
            std::process::abort();
        }
    });
    let output = test();
    drop(ended);
    output
}

fn block_on<F: Future>(future: F) -> F::Output {
    within(|| runtime::block_on(future))
}

fn wait_until(is_true: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_true() {
        assert!(start.elapsed() < LIMIT, "no progress");
        std::thread::yield_now();
    }
}

fn tasks(most: usize) -> Limits {
    Limits {
        tasks: Some(most),
        ..Limits::default()
    }
}

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn full<T>(result: &Result<T, JoinError>) -> bool {
    matches!(result, Err(JoinError::Full))
}

#[test]
fn a_spawn_inside_a_nested_block_on_belongs_to_the_scope() {
    let runtime = runtime(2);
    let scope = Scope::new(runtime.spawner(), tasks(2));
    let other = Scope::new(runtime.spawner(), tasks(9));
    let spawner = runtime.spawner();
    let parent = scope.try_spawn(async move {
        let inner = spawner.clone();
        let first = runtime::block_on(async move {
            let first = inner.spawn(pending::<()>());
            assert!(full(&inner.spawn(async {}).await), "inside");
            // One more level.
            assert!(runtime::block_on(async {
                full(&inner.spawn(async {}).await)
            }));
            [first]
        });
        assert!(full(&spawner.spawn(async {}).await), "after it");
        drop(first);
    });
    block_on(parent.unwrap()).unwrap();
    assert_eq!(other.used().tasks, Some(0));
    // A thread outside belongs to no scope.
    block_on(runtime.spawn(async {})).unwrap();
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn a_spawn_into_another_runtime_belongs_to_the_scope() {
    let (one, two) = (runtime(1), runtime(1));
    let scope = Scope::new(one.spawner(), tasks(1));
    let spawner = two.spawner();
    let parent = scope.try_spawn(async move { spawner.spawn(async {}).await });
    assert!(full(&block_on(parent.unwrap()).unwrap()));
    one.shutdown(LIMIT).unwrap();
    two.shutdown(LIMIT).unwrap();
}

#[test]
fn a_waiting_spawn_gets_the_place_of_a_task_that_is_gone() {
    /// The place is free only after this.
    struct Slow(Arc<AtomicUsize>);
    impl Drop for Slow {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(20));
            self.0.fetch_add(1, SeqCst);
        }
    }
    let runtime = runtime(2);
    let scope = Scope::new(runtime.spawner(), tasks(1));
    let gone = Arc::new(AtomicUsize::new(0));
    let guard = Slow(gone.clone());
    let held = scope.try_spawn(async move {
        let _guard = guard;
        pending::<()>().await;
    });
    let count = gone.clone();
    let mut wait = pin!(scope.spawn_wait(async move { count.load(SeqCst) }));
    assert!(poll(wait.as_mut()).is_pending());
    assert!(scope.try_spawn(async {}).is_err());
    drop(held);
    assert_eq!(block_on(async { wait.await.unwrap().await }), Ok(1));
    wait_until(|| scope.used().tasks == Some(0));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn a_dropped_wait_drops_its_future_and_passes_the_place_on() {
    let runtime = runtime(1);
    let scope = Scope::new(runtime.spawner(), tasks(1));
    let held = runtime::block_on(scope.reserve()).unwrap();
    let marker = Arc::new(());
    let owned = marker.clone();
    let mut first = Box::pin(scope.spawn_wait(async move { drop(owned) }));
    let mut second = pin!(scope.spawn_wait(async { 2 }));
    assert!(poll(first.as_mut()).is_pending() && poll(second.as_mut()).is_pending());
    // The place goes to the first one, which then leaves.
    drop(held);
    drop(first);
    assert_eq!(Arc::strong_count(&marker), 1);
    assert_eq!(block_on(async { second.await.unwrap().await }), Ok(2));
    runtime.shutdown(LIMIT).unwrap();
}

// The derived checks poll a call with one waker only, so they cannot see this.
#[test]
fn a_wait_rings_the_waker_of_its_last_poll() {
    #[derive(Default)]
    struct Bell(AtomicUsize);
    impl Wake for Bell {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, SeqCst);
        }
    }
    let room = Arc::new(Room::new(1));
    assert!(room.try_take(1));
    let mut wait = pin!(room.take(1));
    let (old, new) = (Arc::new(Bell::default()), Arc::new(Bell::default()));
    for bell in [&old, &new] {
        let waker = Waker::from(bell.clone());
        let polled = wait.as_mut().poll(&mut Context::from_waker(&waker));
        assert!(polled.is_pending());
    }
    assert_eq!(Arc::strong_count(&old), 1, "the old waker is gone");
    room.give_back(1).run();
    assert_eq!((old.0.load(SeqCst), new.0.load(SeqCst)), (0, 1));
    assert_eq!(poll(wait), Poll::Ready(Ok(())));
}

#[test]
fn a_spawner_waits_for_the_scope_of_the_running_task() {
    let runtime = runtime(2);
    let scope = Scope::new(runtime.spawner(), tasks(2));
    let done = Arc::new(AtomicUsize::new(0));
    let count = done.clone();
    let parent = scope.try_spawn(async move {
        let spawner = Spawner::current().unwrap();
        for _ in 0..50 {
            let count = count.clone();
            let child = async move {
                assert!(Scope::current().unwrap().used().tasks.unwrap() <= 2);
                count.fetch_add(1, SeqCst);
            };
            // Detached, and still in the scope.
            spawner.spawn_wait(child).await.detach();
        }
        // Sets and groups wait as well. Each child leaves its place when it ends.
        let (mut set, mut group) = (spawner.join_set(), spawner.group());
        for number in 0..5 {
            set.spawn_wait(async move { number }).await;
            group.spawn_wait(async move { number }).await;
        }
        assert_eq!(group.join_all().await, [Ok(0), Ok(1), Ok(2), Ok(3), Ok(4)]);
        let mut sum = 0;
        while let Some((_, result)) = set.join_next().await {
            sum += result.unwrap();
        }
        assert_eq!(sum, 10);
        // A section waits as well.
        spawner.shield(async { 7 }).await
    });
    assert_eq!(block_on(parent.unwrap()).unwrap(), Ok(7));
    wait_until(|| done.load(SeqCst) == 50);
    // Without a scope nothing waits.
    let spawner = runtime.spawner();
    let mut free = pin!(spawner.spawn_wait(async { 1 }));
    let Poll::Ready(task) = poll(free.as_mut()) else {
        panic!("it waits without a limit")
    };
    assert_eq!(block_on(task), Ok(1));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn bytes_are_charged_until_they_are_dropped() {
    let runtime = runtime(1);
    let limits = Limits {
        bytes: Some(100),
        ..Limits::default()
    };
    let scope = Scope::new(runtime.spawner(), limits);
    let most = block_on(scope.charge(100)).unwrap();
    assert_eq!((most.bytes(), scope.used().bytes), (100, Some(100)));
    assert!(scope.try_charge(1).is_none());
    assert!(matches!(block_on(scope.charge(101)), Err(NoRoom::TooLarge)));
    let mut wait = pin!(scope.charge(60));
    assert!(poll(wait.as_mut()).is_pending());
    drop(most);
    // The waiting call has its bytes, and a small one still fits.
    assert!(scope.try_charge(50).is_none());
    let small = scope.try_charge(40).unwrap();
    let Poll::Ready(Ok(charge)) = poll(wait.as_mut()) else {
        panic!("the bytes are there")
    };
    drop((small, charge));
    assert_eq!(scope.used().bytes, Some(0));
    // Tasks are not limited here.
    assert_eq!(scope.used().tasks, None);
    let many: Vec<_> = (0..100).map(|_| scope.try_spawn(async {})).collect();
    assert!(many.into_iter().all(|task| task.is_ok()));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
#[cfg_attr(miri, ignore = "the idle threads of the shared pool outlive the test")]
fn a_job_keeps_its_place_until_it_ends() {
    let runtime = runtime(2);
    let limits = Limits {
        jobs: Some(1),
        ..Limits::default()
    };
    let scope = Scope::new(runtime.spawner(), limits);
    let (open, gate) = mpsc::channel::<()>();
    let mut left = Box::pin(scope.block(move || gate.recv()));
    assert!(poll(left.as_mut()).is_pending());
    drop(left);
    // Nobody waits for the job any more. It still runs.
    let mut next = pin!(scope.block(|| 5));
    assert!(poll(next.as_mut()).is_pending());
    assert_eq!(scope.used().jobs, Some(1));
    open.send(()).unwrap();
    assert_eq!(block_on(next).unwrap(), 5);
    // A panic gives the place back.
    let failed = block_on(scope.block(|| std::panic::resume_unwind(Box::new(()))));
    assert!(matches!(failed, Err::<(), _>(BlockError::Job(_))));
    assert_eq!(block_on(scope.block(|| 6)).unwrap(), 6);
    wait_until(|| scope.used().jobs == Some(0));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
#[cfg_attr(miri, ignore = "the idle threads of the shared pool outlive the test")]
fn jobs_never_exceed_the_limit() {
    let runtime = runtime(2);
    let limits = Limits {
        jobs: Some(3),
        ..Limits::default()
    };
    let scope = Scope::new(runtime.spawner(), limits);
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut set = runtime.join_set();
    for _ in 0..40 {
        let (scope, now, most) = (scope.clone(), now.clone(), most.clone());
        set.spawn(async move {
            let job = move || {
                most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                now.fetch_sub(1, SeqCst);
            };
            scope.block(job).await.unwrap();
        });
    }
    while let Some((_, result)) = block_on(set.join_next()) {
        result.unwrap();
    }
    assert!((1..=3).contains(&most.load(SeqCst)));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn closing_a_scope_answers_everybody_who_waits() {
    let runtime = runtime(1);
    let limits = Limits {
        tasks: Some(1),
        bytes: Some(1),
        jobs: Some(1),
        time: None,
    };
    let scope = Scope::new(runtime.spawner(), limits);
    // Before the task that waits until nobody has it.
    let byte = scope.try_charge(1).unwrap();
    let inner = scope.clone();
    let task = scope.try_spawn(async move {
        while inner.used().bytes != Some(0) {
            sleep(Duration::from_millis(1)).await;
        }
        // Admitted before the close, and refused in it.
        full(&Spawner::current().unwrap().spawn(async {}).await)
    });
    let mut spawn = pin!(scope.spawn_wait(async { 3 }));
    let mut charge = pin!(scope.charge(1));
    assert!(poll(spawn.as_mut()).is_pending() && poll(charge.as_mut()).is_pending());
    scope.close();
    let back = block_on(spawn).expect_err("closed").0;
    assert_eq!(block_on(back), 3, "the future comes back");
    assert!(matches!(block_on(charge), Err(NoRoom::Closed)));
    assert!(matches!(
        block_on(scope.block(|| ())),
        Err(BlockError::NoRoom(NoRoom::Closed))
    ));
    drop(byte);
    assert_eq!(block_on(task.unwrap()), Ok(true));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn the_end_of_the_runtime_leaves_nobody_waiting() {
    let runtime = runtime(1);
    let scope = Scope::new(runtime.spawner(), tasks(1));
    let held = scope.try_spawn(pending::<()>()).unwrap();
    let mut wait = pin!(scope.spawn_wait(async {}));
    assert!(poll(wait.as_mut()).is_pending());
    runtime.shutdown(LIMIT).unwrap();
    // The task that had the place is gone, so the next one gets it, and the runtime refuses it.
    let late = block_on(wait).unwrap();
    assert!(matches!(block_on(late), Err(JoinError::Closed)));
    assert!(matches!(block_on(held), Err(JoinError::Cancelled)));
    assert_eq!(scope.used().tasks, Some(0));
}

fn time(limit: Duration) -> Limits {
    Limits {
        time: Some(limit),
        ..Limits::default()
    }
}

#[test]
#[cfg_attr(miri, ignore = "the thread of the process queue never ends")]
fn the_end_of_the_runtime_is_not_the_end_of_the_time() {
    let runtime = runtime(1);
    let scope = Scope::new(runtime.spawner(), time(Duration::from_secs(3_600)));
    let task = scope.try_spawn(pending::<()>()).unwrap();
    let (local, parent) = (scope.clone(), scope.clone());
    // One that is pinned belongs to the scope as well.
    let pinned = parent.try_spawn(async move {
        let handle = ritsu_core_proto::local::spawn_local(pending::<()>());
        handle.detach();
        assert!(local.used().time.unwrap() < Duration::from_secs(3_600));
    });
    block_on(pinned.unwrap()).unwrap();
    // This wakes all timers, also those that are not due.
    runtime.shutdown(LIMIT).unwrap();
    assert!(
        poll(pin!(scope.over())).is_pending(),
        "the time is not over"
    );
    assert_eq!(block_on(task), Err(JoinError::Cancelled));
    assert!(scope.overdue().is_empty());
    assert_eq!(scope.used().tasks, None);
}
