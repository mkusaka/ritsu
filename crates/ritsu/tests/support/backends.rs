//! One constructor per worker backend, so a test can visit all of them.
#![allow(dead_code)]
use ritsu::{io::IoDriver, runtime::ExperimentalBackend as Backend, Runtime};
use std::io;

pub type Start = fn(usize, usize) -> io::Result<Runtime>;

/// Every backend, with the reactor thread. All but the first allow stealing.
pub const ALL: &[Start] = &[
    fixed,
    stealing,
    #[cfg(target_has_atomic = "64")]
    ticket,
    #[cfg(target_has_atomic = "64")]
    inline,
    #[cfg(target_has_atomic = "64")]
    atomic,
    #[cfg(target_has_atomic = "64")]
    slots,
    #[cfg(target_has_atomic = "64")]
    embedded,
];

/// The same backends with workers that wait for their own sockets. Targets
/// without that driver repeat the entries above.
pub const POLLING: &[Start] = &[
    |w, c| polling(w, c, false, Backend::Mutex),
    |w, c| polling(w, c, true, Backend::Mutex),
    #[cfg(target_has_atomic = "64")]
    |w, c| polling(w, c, true, Backend::Ticket),
    #[cfg(target_has_atomic = "64")]
    |w, c| polling(w, c, true, Backend::Inline),
    #[cfg(target_has_atomic = "64")]
    |w, c| polling(w, c, true, Backend::Atomic),
    #[cfg(target_has_atomic = "64")]
    |w, c| polling(w, c, true, Backend::AtomicSlots),
    #[cfg(target_has_atomic = "64")]
    |w, c| polling(w, c, true, Backend::Embedded),
];

fn polling(
    workers: usize,
    capacity: usize,
    stealing: bool,
    backend: Backend,
) -> io::Result<Runtime> {
    let runtime = Runtime::builder()
        .workers(workers)
        .capacity(capacity)
        .work_stealing(stealing)
        .experimental_backend(backend)
        .max_embedded_size(usize::MAX)
        .io_driver(IoDriver::Worker)
        .build()?;
    let native = cfg!(any(target_os = "linux", target_os = "macos"));
    assert_eq!(runtime.polling_workers(), if native { workers } else { 0 });
    Ok(runtime)
}

/// Every backend with either driver. Miri rejects a process that ends while
/// the reactor thread runs, and a driver keeps that thread.
pub fn both() -> impl Iterator<Item = &'static Start> {
    let polling = if cfg!(miri) { &[] } else { POLLING };
    ALL.iter().chain(polling)
}

/// Runtime::new, except under Miri. See [`both`].
pub fn new(workers: usize, capacity: usize) -> io::Result<Runtime> {
    if cfg!(miri) {
        return fixed(workers, capacity);
    }
    Runtime::new(workers, capacity)
}
/// Runtime::with_work_stealing, except under Miri. See [`both`].
pub fn with_work_stealing(workers: usize, capacity: usize) -> io::Result<Runtime> {
    if cfg!(miri) {
        return stealing(workers, capacity);
    }
    Runtime::with_work_stealing(workers, capacity)
}

/// Runtime::new with the reactor thread.
pub fn fixed(workers: usize, capacity: usize) -> io::Result<Runtime> {
    Runtime::builder()
        .workers(workers)
        .capacity(capacity)
        .io_driver(IoDriver::ReactorThread)
        .build()
}
/// Runtime::with_work_stealing with the reactor thread.
pub fn stealing(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, Backend::Mutex, 0)
}
fn start(workers: usize, capacity: usize, backend: Backend, limit: usize) -> io::Result<Runtime> {
    Runtime::builder()
        .io_driver(IoDriver::ReactorThread)
        .workers(workers)
        .capacity(capacity)
        .work_stealing(true)
        .experimental_backend(backend)
        .max_embedded_size(limit)
        .build()
}
#[cfg(target_has_atomic = "64")]
pub fn ticket(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, Backend::Ticket, 0)
}
#[cfg(target_has_atomic = "64")]
pub fn inline(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, Backend::Inline, 0)
}
#[cfg(target_has_atomic = "64")]
pub fn atomic(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, Backend::Atomic, 0)
}
#[cfg(target_has_atomic = "64")]
pub fn slots(workers: usize, capacity: usize) -> io::Result<Runtime> {
    start(workers, capacity, Backend::AtomicSlots, 0)
}
/// Embed the wake route of every task, whatever its size.
#[cfg(target_has_atomic = "64")]
pub fn embedded(workers: usize, capacity: usize) -> io::Result<Runtime> {
    bounded(workers, capacity, usize::MAX)
}
#[cfg(target_has_atomic = "64")]
pub fn bounded(workers: usize, capacity: usize, limit: usize) -> io::Result<Runtime> {
    start(workers, capacity, Backend::Embedded, limit)
}
