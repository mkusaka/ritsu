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

/// Worker registration and paired inbox accounting at serialized action boundaries.
pub mod remote {
    use super::join::{finish, Slot};
    include!("remote.rs");
    macro_rules! documented {
        ($f0:item $f1:item $f2:item $f3:item $f4:item $f5:item $f6:item) => {
            /// Register a worker waker. Returns false with the unused waker if the
            /// registration is closed, otherwise true with the displaced waker.
            $f0
            /// Close the registration and return the stored waker.
            $f1
            /// Take the slot's contents and leave it as taken.
            $f2
            $f3
            $f4
            /// Move one unit of live-task accounting between workers. The source must be
            /// positive and the destination must not overflow.
            $f5
            /// Release one live task. Returns true if the worker was at capacity and
            /// should look for more work.
            $f6
        };
    }
    remote_steps!(documented);
}

include!("cancellation.rs");

pub mod completion_queue;

pub mod receipt;
