//! Prototype of the task core in `docs/task-core.md`. Not for use.
//!
//! A started task can move between workers. Nothing here is part of `ritsu`.
//!
//! On Windows it has tasks, timers and limits. Sockets are those of `ritsu`, which report to a driver
//! of their own there, and there are no signals and child processes.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

mod base;
pub mod closing;
#[cfg(all(unix, not(ritsu_model)))]
#[path = "../../ritsu/src/io/datagram.rs"]
mod datagram;
mod driver;
mod sleep;
#[cfg(all(test, not(ritsu_model)))]
mod sleep_test;
#[cfg(all(unix, not(ritsu_model)))]
mod future {
    //! The names that the files of `ritsu` use, see `io`.
    pub(crate) use crate::base::{race, try_join};
}
pub mod group;
#[cfg(all(unix, not(ritsu_model)))]
mod io;
pub mod local;
mod marks;
#[cfg(feature = "counters")]
pub mod metrics;
#[cfg(all(unix, not(ritsu_model)))]
pub mod net;
mod park;
// place.rs remains an input to the historical placement proof and replay test.
mod probe;
#[cfg(all(unix, not(ritsu_model)))]
#[path = "../../ritsu/src/process.rs"]
pub mod process;
pub mod readiness;
pub mod room;
pub mod runtime;
pub mod scope;
#[cfg(all(unix, not(ritsu_model)))]
#[path = "../../ritsu/src/signal.rs"]
pub mod signal;
mod slab;
pub mod source;
#[cfg(all(unix, not(ritsu_model)))]
pub mod split;
pub mod state;
pub mod supervise;
mod sys;
pub mod task;
pub mod term;
pub mod time;
mod timers;
#[cfg(all(unix, not(ritsu_model)))]
pub mod udp;
#[cfg(all(unix, not(ritsu_model)))]
pub mod unix;
mod waiters;

/// For the unit tests of the files of `ritsu`.
#[cfg(all(test, unix, not(ritsu_model)))]
struct LocalExecutor(runtime::Runtime);
#[cfg(all(test, unix, not(ritsu_model)))]
impl LocalExecutor {
    fn new() -> Self {
        Self(runtime::Builder::new(1).build().unwrap())
    }
    fn run_until<F: std::future::Future>(&self, future: F) -> F::Output {
        self.0.block_on(future)
    }
}
