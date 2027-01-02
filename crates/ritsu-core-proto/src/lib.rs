//! Prototype of the task core in `docs/task-core.md`. Not for use.
//!
//! A started task can move between workers. Nothing here is part of `ritsu`.
//!
//! On Windows it has tasks, timers and limits. Sockets are those of `ritsu`, which report to a driver
//! of their own there, and there are no signals and child processes.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
macro_rules! runtime_lock {
    ($mutex:expr, $class:ident) => {{
        #[cfg(all(feature = "runtime-debug", not(ritsu_model)))]
        let guard =
            crate::debug::locks::lock($mutex, crate::debug::locks::Class::$class, false, || {});
        #[cfg(not(all(feature = "runtime-debug", not(ritsu_model))))]
        let guard = $mutex.lock().unwrap();
        guard
    }};
}

mod base;
pub mod closing;
#[cfg(all(unix, not(ritsu_model)))]
mod coop {
    pub(crate) use crate::base::checkpoint;
}
#[cfg(all(unix, not(ritsu_model)))]
#[path = "../../ritsu/src/io/datagram.rs"]
mod datagram;
#[cfg(all(feature = "runtime-debug", not(ritsu_model)))]
pub use base::runtime_debug as debug;
mod driver;
mod duty;
#[cfg(all(unix, not(ritsu_model)))]
mod future {
    //! The names that the files of `ritsu` use, see `io`.
    pub(crate) use crate::base::{race, try_join};
}
#[cfg(not(ritsu_model))]
mod executor;
pub mod group;
#[cfg(all(unix, not(ritsu_model)))]
pub mod io;
pub mod local;
#[cfg(not(ritsu_model))]
pub use executor::LocalExecutor;
mod marks;
#[cfg(feature = "counters")]
pub mod metrics;
#[cfg(all(unix, not(ritsu_model)))]
pub mod net;
mod park;
pub mod place;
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
