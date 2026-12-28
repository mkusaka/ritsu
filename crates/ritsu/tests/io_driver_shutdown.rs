//! The process-wide thread beside drivers. One test, since it is shared.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use ritsu::{
    internal::shutdown_idle_reactor,
    io::{IoDriver, UnixStream},
    time::timeout,
    LocalExecutor, Runtime,
};
use std::time::{Duration, Instant};

fn descriptors() -> usize {
    std::fs::read_dir("/dev/fd").unwrap().count()
}
fn exchange(executor: &LocalExecutor, pair: &mut (UnixStream, UnixStream)) {
    executor
        .run_until(timeout(Duration::from_secs(60), async {
            let mut byte = [0];
            pair.0.write_all(b"x").await.unwrap();
            pair.1.read_exact(&mut byte).await.unwrap();
        }))
        .unwrap();
}

/// Present core only: it asks when the reactor thread ends.
#[test]
fn drivers_keep_the_watchdog_and_release_everything() {
    assert!(!shutdown_idle_reactor().unwrap());
    // Without drivers a runtime does not start the thread.
    let plain = Runtime::builder()
        .workers(2)
        .io_driver(IoDriver::ReactorThread)
        .build()
        .unwrap();
    plain.block_on(async {});
    assert!(!shutdown_idle_reactor().unwrap());
    drop(plain);
    let runtime = Runtime::new(2, 4).unwrap();
    assert_eq!(runtime.polling_workers(), 2);
    assert!(!shutdown_idle_reactor().unwrap(), "a driver needs it");
    let mut pair = runtime.block_on(async { UnixStream::pair().unwrap() });
    drop(runtime);
    // The pair still belongs to a queue that nobody serves.
    assert!(shutdown_idle_reactor().unwrap());
    assert!(!shutdown_idle_reactor().unwrap());
    let plain = LocalExecutor::new();
    exchange(&plain, &mut pair);
    let own = LocalExecutor::with_io_driver(IoDriver::Worker);
    exchange(&own, &mut pair);
    drop(own);
    drop(pair);
    // The queue of the reader can still be in use by the thread for a moment.
    let end = Instant::now() + Duration::from_secs(60);
    while !shutdown_idle_reactor().unwrap() {
        assert!(Instant::now() < end, "something still holds the thread");
        std::thread::yield_now();
    }

    let before = descriptors();
    for _ in 0..100 {
        let own = LocalExecutor::with_io_driver(IoDriver::Worker);
        let mut pair = UnixStream::pair().unwrap();
        exchange(&own, &mut pair);
        let runtime = Runtime::builder()
            .workers(1)
            .io_driver(IoDriver::Worker)
            .build()
            .unwrap();
        runtime.block_on(async {});
        drop((own, runtime, pair));
        while !shutdown_idle_reactor().unwrap() {
            assert!(Instant::now() < end, "something still holds the thread");
            std::thread::yield_now();
        }
    }
    assert_eq!(descriptors(), before);
}
