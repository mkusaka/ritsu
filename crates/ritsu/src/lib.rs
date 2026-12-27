//! Cooperative execution for thread-local futures with thread-safe notification.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use verus_async as state;

/// Run an async main function or test on a [LocalExecutor].
#[cfg(feature = "macros")]
pub use ritsu_macros::{main, test};

mod executor;
mod hint_steps;
pub use executor::{Cancelled, LocalExecutor, Task};
pub mod oneshot;
pub mod runtime;
pub use runtime::{JoinError, Runtime};
pub mod blocking;
pub mod io;
pub mod sim;
pub mod sync;

pub mod files;
#[cfg(all(target_os = "linux", feature = "uring"))]
pub mod uring;

#[cfg(feature = "compact")]
pub mod compact;
mod uring_state;
use std::sync::atomic;
pub mod channel;
pub mod coop;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
pub mod fs;
pub mod future;
#[cfg(target_has_atomic = "64")]
pub mod mailbox;
#[cfg(target_has_atomic = "64")]
mod marks;
pub mod primitives;
#[cfg(all(unix, feature = "process"))]
pub mod process;
#[cfg(all(unix, feature = "signal"))]
pub mod signal;
pub mod stdio;
pub mod stream;
pub mod supervisor;
pub mod task_local;
#[cfg(target_has_atomic = "64")]
pub mod ticket_executor;
pub mod time;
