//! Runtime configuration, block_on and lookup of the current runtime.
#[path = "support/runtimes.rs"]
mod runtimes;
use ritsu::{
    runtime::{NoRuntime, Spawner},
    LocalExecutor, Runtime,
};
use std::{
    cell::Cell,
    future::pending,
    io::ErrorKind,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    sync::mpsc,
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

#[test]
fn defaults_start_and_invalid_options_are_refused() {
    let rt = Runtime::builder().build().unwrap();
    let name = rt.block_on(async {
        let task = rt.spawn(async { thread::current().name().map(String::from) });
        task.unwrap().await.unwrap()
    });
    assert!(name.unwrap().starts_with("ritsu-"));
    for bad in [
        Runtime::builder().workers(0),
        Runtime::builder().workers(65),
        Runtime::builder().workers(2).capacity(usize::MAX),
        Runtime::builder().capacity(0),
        Runtime::builder().thread_name("a\0b"),
    ] {
        assert_eq!(bad.build().err().unwrap().kind(), ErrorKind::InvalidInput);
    }
}

#[test]
fn thread_name_and_capacity_apply_to_the_runtime() {
    let rt = Runtime::builder()
        .workers(2)
        .capacity(3)
        .thread_name("app")
        .build()
        .unwrap();
    let name = rt.spawn(async { thread::current().name().unwrap().to_owned() });
    let name = rt.block_on(name.unwrap()).unwrap();
    assert!(["app-0", "app-1"].contains(&name.as_str()), "{name}");
    let held: Vec<_> = (0..6).map(|_| rt.spawn(pending::<()>()).unwrap()).collect();
    assert!(rt.spawn(async {}).unwrap_err().is_full());
    drop(held);
}

#[test]
fn block_on_runs_a_borrowing_local_root_here() {
    for start in runtimes::ALL {
        let rt = start(2, 4).unwrap();
        let count = Rc::new(Cell::new(0));
        let local = count.clone();
        let value = rt.block_on(async {
            for _ in 0..16 {
                let task = rt.spawn_wait(async { 1 }).await.unwrap();
                local.set(local.get() + task.await.unwrap());
            }
            thread::current().id()
        });
        assert_eq!(value, thread::current().id());
        assert_eq!(count.get(), 16);
    }
}

#[test]
fn block_on_refuses_its_own_worker_and_restores_context_after_a_panic() {
    for start in runtimes::ALL {
        let rt = std::sync::Arc::new(start(1, 4).unwrap());
        let own = rt.clone();
        let task = rt.spawn(async move { own.block_on(async {}) }).unwrap();
        assert!(rt.block_on(task).unwrap_err().is_panic());
        let failed = catch_unwind(AssertUnwindSafe(|| rt.block_on(async { panic!("root") })));
        assert!(failed.is_err());
        assert!(Spawner::current().is_err());
        // The worker is still in its own runtime.
        let task = rt.spawn(async { Spawner::current().is_ok() }).unwrap();
        assert_eq!(rt.block_on(task), Ok(true));
    }
}

struct Report(mpsc::Sender<Result<(), NoRuntime>>);
impl Drop for Report {
    fn drop(&mut self) {
        let _ = self.0.send(Spawner::current().map(drop));
    }
}

#[test]
fn tasks_and_their_destructors_find_their_own_runtime() {
    assert_eq!(Spawner::current().err(), Some(NoRuntime));
    LocalExecutor::new().run_until(async { assert!(Spawner::current().is_err()) });
    for start in runtimes::ALL {
        // Names tell the runtimes apart. Each sees only its own.
        let outer = start(2, 4).unwrap();
        let inner = Runtime::builder()
            .workers(1)
            .thread_name("inner")
            .build()
            .unwrap();
        let name = || async { thread::current().name().unwrap().to_owned() };
        let nested = outer
            .spawn(async move {
                let current = || Spawner::current().unwrap();
                let first = current().spawn(name()).unwrap().await.unwrap();
                let second = inner.block_on(async {
                    let task = current().spawn(name()).unwrap();
                    task.await.unwrap()
                });
                let mut group = current().group();
                group.spawn(name()).unwrap();
                let third = group.join_next().await.unwrap().unwrap();
                let mut set = current().join_set();
                set.spawn(name()).unwrap();
                let fourth = set.join_next().await.unwrap().1.unwrap();
                [first, second, third, fourth]
            })
            .unwrap();
        let names = outer.block_on(nested).unwrap();
        assert_eq!(
            names.map(|n| n.starts_with("inner")),
            [false, true, false, false]
        );
        let (send, received) = mpsc::channel();
        let report = Report(send);
        let task = outer
            .spawn(async move {
                pending::<()>().await;
                drop(report);
            })
            .unwrap();
        outer.shutdown();
        assert_eq!(received.recv_timeout(LIMIT).unwrap(), Ok(()));
        drop(task);
    }
}
