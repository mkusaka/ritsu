//! Exhaust descriptors only in the child, not in the test runner.
#![cfg(all(not(miri), any(target_os = "linux", target_os = "macos")))]
use ritsu::{io::IoDriver, time::sleep, LocalExecutor, Runtime};
use std::{fs::File, process::Command, time::Duration};

#[test]
fn shared_runtime_setup_refuses_descriptor_exhaustion_without_leaking() {
    let build = |io| Runtime::builder().workers(3).io_driver(io).build();
    if std::env::var_os("RITSU_FEW_DESCRIPTORS").is_none() {
        for io in [IoDriver::Worker, IoDriver::ReactorThread] {
            let runtime = build(io).unwrap();
            runtime
                .block_on(runtime.spawn(sleep(Duration::from_millis(2))).unwrap())
                .unwrap();
            LocalExecutor::with_io_driver(io).run_until(sleep(Duration::from_millis(2)));
        }
        let child = Command::new("sh")
            .args(["-c", "ulimit -n 32 && exec \"$0\" --nocapture"])
            .arg(std::env::current_exe().unwrap())
            .env("RITSU_FEW_DESCRIPTORS", "1")
            .status()
            .unwrap();
        assert!(child.success());
        return;
    }

    let live = build(IoDriver::Worker).unwrap();
    let open = || File::open("/dev/null");
    let mut files = Vec::new();
    while let Ok(fd) = open() {
        files.push(fd);
        assert!(files.len() < 64, "child limit not applied");
    }
    let full = Some(rustix::io::Errno::MFILE.raw_os_error());
    for free in 0..3 {
        files.truncate(files.len() - free);
        #[cfg(feature = "signal")]
        if free == 0 {
            use ritsu::signal::{Signal, SignalKind};
            assert_eq!(
                Signal::new(SignalKind::USER_DEFINED1)
                    .err()
                    .unwrap()
                    .raw_os_error(),
                full
            );
        }
        assert_eq!(build(IoDriver::Worker).err().unwrap().raw_os_error(), full);
        files.extend((0..free).map(|_| open().unwrap()));
        assert_eq!(open().unwrap_err().raw_os_error(), full);
    }
    live.block_on(live.spawn(sleep(Duration::from_millis(2))).unwrap())
        .unwrap();
    live.shutdown_timeout(Duration::from_secs(60)).unwrap();
    drop(files);
    build(IoDriver::Worker).unwrap().shutdown();
}
