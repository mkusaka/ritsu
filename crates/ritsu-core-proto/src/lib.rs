//! Prototype of the task core in `docs/task-core.md`. Not for use.
//!
//! A started task can move between workers. Nothing here is part of `ritsu`.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

mod driver;
mod duty;
pub mod local;
mod marks;
#[cfg(not(ritsu_model))]
pub mod net;
mod park;
pub mod runtime;
pub mod scope;
mod slab;
pub mod source;
pub mod state;
mod sys;
#[cfg(not(feature = "plain-cells"))]
pub mod task;
/// The version before the rights were values. For one comparison, then it goes.
#[cfg(feature = "plain-cells")]
#[path = "task_plain.rs"]
pub mod task;
