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
#[cfg(all(test, not(ritsu_core_model)))]
pub(crate) use ritsu::channel;
#[path = "../../ritsu/src/core/closing.rs"]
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
#[path = "../../ritsu/src/core/group.rs"]
pub mod group;
#[cfg(all(unix, not(ritsu_model)))]
pub mod io;
#[path = "../../ritsu/src/core/local.rs"]
pub mod local;
#[cfg(not(ritsu_model))]
pub use executor::LocalExecutor;
#[path = "../../ritsu/src/core/marks.rs"]
mod marks;
#[cfg(feature = "counters")]
pub mod metrics;
#[cfg(all(unix, not(ritsu_model)))]
pub mod net;
#[path = "../../ritsu/src/core/park.rs"]
mod park;
#[path = "../../ritsu/src/core/place.rs"]
pub mod place;
#[path = "../../ritsu/src/core/probe.rs"]
mod probe;
#[cfg(all(unix, not(ritsu_model)))]
#[path = "../../ritsu/src/process.rs"]
pub mod process;
#[path = "../../ritsu/src/core/readiness.rs"]
pub mod readiness;
#[path = "../../ritsu/src/core/room.rs"]
pub mod room;
pub mod runtime;
#[path = "../../ritsu/src/core/scope.rs"]
pub mod scope;
#[cfg(all(unix, not(ritsu_model)))]
#[path = "../../ritsu/src/signal.rs"]
pub mod signal;
#[path = "../../ritsu/src/core/slab.rs"]
mod slab;
pub mod source;
#[cfg(all(unix, not(ritsu_model)))]
pub mod split;
#[path = "../../ritsu/src/core/state.rs"]
pub mod state;
pub mod supervise;
mod sys;
#[path = "../../ritsu/src/core/task.rs"]
pub mod task;
#[path = "../../ritsu/src/core/term.rs"]
pub mod term;
#[path = "../../ritsu/src/core/time.rs"]
pub mod time;
#[path = "../../ritsu/src/core/timers.rs"]
mod timers;
#[cfg(all(unix, not(ritsu_model)))]
pub mod udp;
#[cfg(all(unix, not(ritsu_model)))]
pub mod unix;
#[path = "../../ritsu/src/core/waiters.rs"]
mod waiters;

// Namespace used by the same sources under ritsu/src/core.
mod moving_core {
    pub(crate) use crate::*;
}
