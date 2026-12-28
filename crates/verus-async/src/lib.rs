#![forbid(unsafe_code)]
//! Executor-independent task lifecycle.
//!
//! Start in [State::Queued] with one runnable. Serialize transitions per task
//! and carry out each returned [Effect] once. A caller must preserve enqueue
//! obligations until publication and reject stale task identities on reuse.
//! A running poll retains exclusive access even after cancellation is requested.

macro_rules! rust_items {
    ($($item:item)*) => { $($item)* };
}

include!("machine.rs");
define_machine!(rust_items, [const]);

pub mod join;

pub mod waiter;

pub mod budget;

pub mod remote;

include!("cancellation.rs");

pub mod completion_queue;

pub mod receipt;
