//! Cooperative execution for thread-local futures with thread-safe notification.
#![forbid(unsafe_code)]

use verus_async as state;

mod executor;
pub use executor::{Cancelled, LocalExecutor, Task};
pub mod oneshot;
pub mod runtime;
pub use runtime::Runtime;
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
#[cfg(target_has_atomic = "64")]
pub mod mailbox;
pub mod primitives;
#[cfg(target_has_atomic = "64")]
pub mod ticket_executor;
