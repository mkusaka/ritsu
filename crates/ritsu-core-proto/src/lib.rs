//! Prototype of the task core in `docs/task-core.md`. Not for use.
//!
//! A started task can move between workers. Nothing here is part of `ritsu`.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

mod idle;
mod park;
pub mod runtime;
mod slab;
pub mod state;
mod sys;
pub mod task;
