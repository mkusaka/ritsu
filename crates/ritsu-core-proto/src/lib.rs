//! Prototype of the task core in `docs/task-core.md`. Not for use.
//!
//! A started task can move between workers. Nothing here is part of `ritsu`.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

mod base;
#[cfg(not(ritsu_model))]
#[path = "../../ritsu/src/io/datagram.rs"]
mod datagram;
mod driver;
mod duty;
pub mod group;
pub mod local;
mod marks;
#[cfg(not(ritsu_model))]
pub mod net;
mod park;
pub mod readiness;
pub mod room;
pub mod runtime;
pub mod scope;
mod slab;
pub mod source;
#[cfg(not(ritsu_model))]
pub mod split;
pub mod state;
pub mod supervise;
mod sys;
pub mod task;
mod timers;
#[cfg(not(ritsu_model))]
pub mod udp;
#[cfg(not(ritsu_model))]
pub mod unix;
mod waiters;
