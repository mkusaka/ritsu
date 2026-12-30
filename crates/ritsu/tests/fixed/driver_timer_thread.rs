//! Which timers need the process-wide timer thread. The thread is shared, so
//! this binary has one test for it, and one that runs in a child process.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use ritsu::{internal::shutdown_idle_timer, io::IoDriver, time::sleep, LocalExecutor, Runtime};
use std::{fs::File, process::Command, time::Duration};
const SHORT: Duration = Duration::from_millis(2);

/// Present core only: it asks which threads serve timers.
#[test]
fn an_owner_needs_no_timer_thread_and_falls_back_to_it() {
    if std::env::var_os("RITSU_FEW_DESCRIPTORS").is_some() {
        return without_descriptors();
    }
    let runtime = |io| Runtime::builder().workers(2).io_driver(io).build().unwrap();
    let own = runtime(IoDriver::Worker);
    own.block_on(async {
        for worker in 0..2 {
            let task = own.spawner().spawn_on(worker, sleep(SHORT)).unwrap();
            task.await.unwrap();
        }
        sleep(SHORT).await;
    });
    LocalExecutor::with_io_driver(IoDriver::Worker).run_until(sleep(SHORT));
    assert!(!shutdown_idle_timer().unwrap(), "the timer thread was used");
    // The other mode, and a thread without any driver.
    let plain = runtime(IoDriver::ReactorThread);
    plain.block_on(plain.spawn(sleep(SHORT)).unwrap()).unwrap();
    assert!(shutdown_idle_timer().unwrap());
    LocalExecutor::new().run_until(sleep(SHORT));
    assert!(shutdown_idle_timer().unwrap());
    // A timer of an owner neither starts the thread nor counts for it.
    own.block_on(async {
        let far = own.spawn(sleep(Duration::from_secs(3600))).unwrap();
        sleep(SHORT).await;
        assert!(!shutdown_idle_timer().unwrap());
        far.abort();
    });

    // Setup fails in a process with few descriptors.
    let exe = std::env::current_exe().unwrap();
    let status = Command::new("sh")
        .args(["-c", "ulimit -n 32 && exec \"$0\" --nocapture"])
        .arg(exe)
        .env("RITSU_FEW_DESCRIPTORS", "1")
        .status()
        .unwrap();
    assert!(status.success());
}

fn without_descriptors() {
    let mut files = Vec::new();
    while files.len() < 64 {
        match File::open("/dev/null") {
            Ok(file) => files.push(file),
            Err(_) => break,
        }
    }
    assert!(files.len() < 64, "the limit had no effect");
    #[cfg(feature = "signal")]
    {
        use ritsu::signal::{Signal, SignalKind};
        // Self-pipe setup must return the OS error, not panic or abort.
        let err = Signal::new(SignalKind::USER_DEFINED1).err().unwrap();
        assert_eq!(
            err.raw_os_error(),
            Some(rustix::io::Errno::MFILE.raw_os_error())
        );
    }
    // None at all, then not enough for everything an owner needs.
    for free in 0..3 {
        files.truncate(files.len() - usize::from(free > 0));
        let executor = LocalExecutor::with_io_driver(IoDriver::Worker);
        let runtime = Runtime::builder()
            .workers(3)
            .io_driver(IoDriver::Worker)
            .build()
            .unwrap();
        println!("{free} free: {} workers poll", runtime.polling_workers());
        if free == 0 {
            assert!(!executor.polls_io());
        }
        assert!(runtime.polling_workers() < 3);
        executor.run_until(async {
            for worker in 0..3 {
                let task = runtime.spawner().spawn_on(worker, sleep(SHORT)).unwrap();
                task.await.unwrap();
            }
            sleep(SHORT).await;
        });
    }
    // At least one worker had to use the thread.
    assert!(shutdown_idle_timer().unwrap());
}
