//! The ways to configure workers, so a test can visit all of them.
#![allow(dead_code)]
use ritsu::{io::IoDriver, Runtime};
use std::io;

pub type Start = fn(usize, usize) -> io::Result<Runtime>;

/// Without and with work stealing, with the reactor thread.
pub const ALL: &[Start] = &[fixed, stealing];

/// The same with workers that wait for their own sockets. Targets without
/// that driver repeat the entries above.
pub const POLLING: &[Start] = &[
    |w, c| start(w, c, false, IoDriver::Worker),
    |w, c| start(w, c, true, IoDriver::Worker),
];

/// All of them. Miri rejects a process that ends while the reactor thread
/// runs, and a driver keeps that thread.
pub fn both() -> impl Iterator<Item = &'static Start> {
    let polling = if cfg!(miri) { &[] } else { POLLING };
    ALL.iter().chain(polling)
}

/// Exercise both admission paths with the default driver (reactor under Miri).
pub const DEFAULT_DRIVER: &[Start] = &[new, with_work_stealing];

/// Runtime::new, except under Miri. See [`both`].
pub fn new(workers: usize, capacity: usize) -> io::Result<Runtime> {
    if cfg!(miri) {
        return fixed(workers, capacity);
    }
    Runtime::new(workers, capacity)
}
// On the present core a free peer can run a job queued behind a blocked poll
// only with stealing enabled. The next core provides that progress by default.
pub const BESIDE_BLOCKED: Start = with_work_stealing;

/// Runtime::with_work_stealing, except under Miri. See [`both`].
pub fn with_work_stealing(workers: usize, capacity: usize) -> io::Result<Runtime> {
    if cfg!(miri) {
        return stealing(workers, capacity);
    }
    Runtime::with_work_stealing(workers, capacity)
}

/// Runtime::new with the reactor thread.
pub fn fixed(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, false, IoDriver::ReactorThread)
}
/// Runtime::with_work_stealing with the reactor thread.
pub fn stealing(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, true, IoDriver::ReactorThread)
}
fn start(workers: usize, capacity: usize, stealing: bool, driver: IoDriver) -> io::Result<Runtime> {
    let runtime = Runtime::builder()
        .workers(workers)
        .capacity(capacity)
        .work_stealing(stealing)
        .io_driver(driver)
        .build()?;
    let native = cfg!(any(target_os = "linux", target_os = "macos"));
    let polling = native && driver == IoDriver::Worker;
    assert_eq!(runtime.polling_workers(), if polling { workers } else { 0 });
    Ok(runtime)
}
