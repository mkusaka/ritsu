//! One constructor per worker backend, so a test can visit all of them.
#![allow(dead_code)]
use ritsu::{runtime::ExperimentalBackend as Backend, Runtime};
use std::io;

pub type Start = fn(usize, usize) -> io::Result<Runtime>;

/// Every backend. All but the first allow stealing.
pub const ALL: &[Start] = &[
    Runtime::new,
    Runtime::with_work_stealing,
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

fn start(workers: usize, capacity: usize, backend: Backend, limit: usize) -> io::Result<Runtime> {
    Runtime::builder()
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
