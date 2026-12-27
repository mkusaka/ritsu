use ritsu::{io::timeout, oneshot, runtime::ExperimentalBackend, LocalExecutor, Runtime};
use std::{future::Future, time::Duration};

const LIMIT: Duration = Duration::from_secs(60);

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("no progress")
}

#[test]
fn outstanding_tasks_are_counted_on_every_backend() {
    use ExperimentalBackend as Backend;
    let mut backends = vec![Backend::Mutex];
    #[cfg(target_has_atomic = "64")]
    backends.extend([
        Backend::Ticket,
        Backend::Inline,
        Backend::Atomic,
        Backend::AtomicSlots,
        Backend::Embedded,
    ]);
    for backend in backends {
        // More than one lane of seats, the last one short.
        let runtime = Runtime::builder()
            .workers(2)
            .capacity(9)
            .experimental_backend(backend)
            .build()
            .unwrap();
        let spawner = runtime.spawner();
        assert_eq!(runtime.outstanding_tasks(), 0);
        let mut gates = Vec::new();
        let mut tasks = Vec::new();
        for _ in 0..9 {
            let (release, gate) = oneshot::channel::<()>();
            gates.push(release);
            tasks.push(spawner.spawn_on(1, gate).unwrap());
        }
        let counts = || [0, 1, 2].map(|id| spawner.outstanding_on(id));
        assert_eq!(counts(), [Some(0), Some(9), None], "{backend:?}");
        assert_eq!(runtime.outstanding_tasks(), 9);
        // A detached task counts until it ends.
        tasks.pop().unwrap().detach();
        gates.remove(0).send(()).unwrap();
        within(tasks.remove(0)).unwrap().unwrap();
        // The slot is released before the result is published.
        assert_eq!(counts(), [Some(0), Some(8), None], "{backend:?}");
        drop(gates);
        for task in tasks {
            within(task).unwrap().unwrap_err();
        }
        let deadline = std::time::Instant::now() + LIMIT;
        while spawner.outstanding_tasks() != 0 {
            assert!(std::time::Instant::now() < deadline, "{backend:?}");
            std::thread::yield_now();
        }
        runtime.shutdown();
        assert_eq!(spawner.outstanding_tasks(), 0);
    }
}
