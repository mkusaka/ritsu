//! An asynchronous runtime. It is experimental, and names can still change.
//!
//! | Start with | For |
//! | --- | --- |
//! | [`LocalExecutor`] | One future on this thread, and tasks that need not be `Send` |
//! | [`Runtime`] | Tasks on worker threads |
//! | [`io`], [`fs`], [`stdio`] | Sockets, files and standard streams |
//! | `process`, `signal` | Child processes and signals, with the features of these names |
//! | [`time`] | Delays, limits, intervals and retries |
//! | [`channel`], [`sync`] | Tasks that work together |
//! | [`future`], [`stream`] | Several futures in one task, and sequences |
//! | [`blocking`] | Calls that block |
//!
//! ```
//! use ritsu::{time::sleep, LocalExecutor};
//! use std::time::Duration;
//!
//! LocalExecutor::new().run_until(async {
//!     sleep(Duration::from_millis(1)).await;
//!     println!("hello");
//! });
//! ```
//!
//! Dropping a future stops it. The documentation of each operation says what is lost
//! then. **Dropping the handle of a task cancels the task**, which is different in
//! Tokio. The page
//! [Coming from Tokio](https://github.com/mkusaka/ritsu/blob/main/docs/guide.md) compares
//! both.
#![warn(missing_docs)]
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use verus_async as state;

/// Run an async main function or test on a [LocalExecutor].
#[cfg(feature = "macros")]
pub use ritsu_macros::{main, test};

// The shell exposes additional experimental entry points and compile-time variants.
#[allow(dead_code, unexpected_cfgs, unused_imports)]
mod core;
mod executor;
mod hint_steps;
pub use executor::{Cancelled, LocalExecutor, Task};
pub mod runtime;
pub use runtime::{JoinError, Runtime};
pub mod blocking;
#[cfg(feature = "internals")]
pub mod internal;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
mod internal;
pub mod io;
pub mod sim;
pub mod sync;

pub mod files;
#[cfg(all(target_os = "linux", feature = "uring"))]
pub mod uring;

mod uring_state;
use std::sync::atomic;
pub mod channel;
pub mod coop;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
pub mod fs;
pub mod future;
#[cfg(target_has_atomic = "64")]
#[cfg_attr(not(feature = "internals"), allow(dead_code))]
mod mailbox;
mod primitives;
#[cfg(all(unix, feature = "process"))]
pub mod process;
#[cfg(all(unix, feature = "signal"))]
pub mod signal;
pub mod stdio;
pub mod stream;
pub mod supervisor;
mod sys;
pub mod task_local;
pub mod time;
mod timed;

/// Compiles and runs the examples of the guide with the doc tests.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide.md")]
struct Guide;

#[cfg(doctest)]
#[doc = include_str!("../../../docs/coming-from-tokio.md")]
struct Migration;
