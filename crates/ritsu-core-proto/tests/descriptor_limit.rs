//! The descriptor limit belongs to a child, never the test runner.
#![cfg(all(not(miri), any(target_os = "linux", target_os = "macos")))]
use ritsu_core_proto::{runtime::Builder, source::sleep};
use std::{fs::File, process::Command, time::Duration};

#[test]
fn a_full_descriptor_table_refuses_setup_but_not_shutdown() {
    if std::env::var_os("RITSU_FEW_DESCRIPTORS").is_none() {
        let status = Command::new("sh")
            .args(["-c", "ulimit -n 32 && exec \"$0\" --nocapture"])
            .arg(std::env::current_exe().unwrap())
            .env("RITSU_FEW_DESCRIPTORS", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let build = || Builder::new(3).build();
    let live = build().unwrap();
    let open = || File::open("/dev/null");
    let mut files = Vec::new();
    while let Ok(file) = open() {
        files.push(file);
        assert!(files.len() < 64, "child limit not applied");
    }
    let full = Some(rustix::io::Errno::MFILE.raw_os_error());
    for free in 0..3 {
        files.truncate(files.len() - free);
        assert_eq!(build().err().unwrap().raw_os_error(), full);
        // A partially constructed driver must return every descriptor.
        files.extend((0..free).map(|_| open().unwrap()));
        assert_eq!(open().unwrap_err().raw_os_error(), full);
    }
    let task = live.spawn(async { sleep(Duration::from_millis(2)).await });
    live.block_on(task).unwrap();
    live.shutdown(Duration::from_secs(60)).unwrap();
    drop(files);
    build().unwrap().shutdown(Duration::from_secs(60)).unwrap();
}
