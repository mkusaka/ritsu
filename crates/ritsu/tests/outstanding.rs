use ritsu::{channel::oneshot, time::timeout, LocalExecutor, Runtime};
use std::{future::Future, time::Duration};

const LIMIT: Duration = Duration::from_secs(60);

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("no progress")
}

#[test]
fn outstanding_tasks_include_detached_tasks_until_completion() {
    check_counts(false);
}

/// Present core only: all tasks submitted to one worker stay there.
#[test]
fn outstanding_tasks_are_counted_per_worker() {
    check_counts(true);
}

fn check_counts(pinned: bool) {
    let runtime = Runtime::builder().workers(2).capacity(9).build().unwrap();
    let spawner = runtime.spawner();
    assert_eq!(runtime.outstanding_tasks(), 0);
    let mut gates = Vec::new();
    let mut tasks = Vec::new();
    for _ in 0..9 {
        let (release, gate) = oneshot::channel::<()>();
        gates.push(release);
        let task = if pinned {
            spawner.spawn_on(1, gate)
        } else {
            spawner.spawn(gate)
        };
        tasks.push(task.unwrap());
    }
    let check = |n| {
        assert_eq!(runtime.outstanding_tasks(), n);
        if pinned {
            let counts = [0, 1, 2].map(|id| spawner.outstanding_on(id));
            assert_eq!(counts, [Some(0), Some(n), None]);
        }
    };
    check(9);
    // A detached task counts until it ends.
    tasks.pop().unwrap().detach();
    gates.remove(0).send(()).unwrap();
    within(tasks.remove(0)).unwrap().unwrap();
    // The slot is released before the result is published.
    check(8);
    drop(gates);
    for task in tasks {
        within(task).unwrap().unwrap_err();
    }
    let deadline = std::time::Instant::now() + LIMIT;
    while spawner.outstanding_tasks() != 0 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    runtime.shutdown();
    assert_eq!(spawner.outstanding_tasks(), 0);
}
