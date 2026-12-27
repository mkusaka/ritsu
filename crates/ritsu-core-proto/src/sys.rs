//! The only door from concurrent code to threads, shared memory, time and
//! randomness.
//!
//! A normal build re-exports the standard library, so this module leaves no trace
//! in a program. The crates in `crates/ritsu-check/models` compile the same
//! sources with `ritsu_model` set to `loom` or `shuttle`, and then every operation
//! below is a point where the checker chooses the order. See `docs/checking.md`.
//!
//! | Path | Difference from the standard library |
//! | --- | --- |
//! | `sync`, `sync::atomic` | None. A wait with a timeout never times out in a model, so that the timeout cannot hide a lost wake |
//! | `cell::UnsafeCell` | Access goes through `with` and `with_mut`, which check for races in Loom |
//! | `thread` | `park_timeout` waits without a limit in a model |
//! | `thread_local!` | No `const` initializers. Use `with` |
//! | `hint` | `spins` cuts the length of an advisory spin loop |
//! | `time::now` | Stands still in a model |
//! | `random::seed` | Chosen by the scheduler in Shuttle and constant in Loom |
//!
//! Code that the models do not run yet still uses the standard library directly.

#[cfg(not(ritsu_model))]
#[path = "sys/native.rs"]
mod chosen;
#[cfg(ritsu_model = "loom")]
#[path = "sys/loom.rs"]
mod chosen;
#[cfg(ritsu_model = "shuttle")]
#[path = "sys/shuttle.rs"]
mod chosen;

pub(crate) use chosen::*;
