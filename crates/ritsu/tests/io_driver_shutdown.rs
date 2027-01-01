//! Run the descriptor census in an isolated test process.
#![cfg(all(not(miri), any(target_os = "linux", target_os = "macos")))]
use ritsu::{
    io::{IoDriver, UnixStream},
    time::timeout,
    LocalExecutor, Runtime,
};
use std::time::Duration;

fn descriptors() -> usize {
    std::fs::read_dir("/dev/fd").unwrap().count()
}

#[test]
fn drivers_release_every_descriptor_and_surviving_sockets_can_move() {
    let exercise = |io| {
        let runtime = Runtime::builder().workers(2).io_driver(io).build().unwrap();
        assert_eq!(runtime.polling_workers(), 2);
        let (mut a, mut b) = runtime.block_on(async { UnixStream::pair().unwrap() });
        drop(runtime);
        LocalExecutor::with_io_driver(io)
            .run_until(timeout(Duration::from_secs(60), async {
                let mut byte = [0];
                a.write_all(b"x").await.unwrap();
                b.read_exact(&mut byte).await.unwrap();
                assert_eq!(byte, *b"x");
            }))
            .unwrap();
    };
    // Warm any process-wide queue before taking the baseline.
    exercise(IoDriver::Worker);
    let before = descriptors();
    for _ in 0..50 {
        exercise(IoDriver::Worker);
        exercise(IoDriver::ReactorThread);
    }
    assert_eq!(descriptors(), before);
}
