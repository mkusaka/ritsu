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

/// FIFO completion announcements with one cancellation-safe parent waiter.
pub mod completion_queue {
    use std::collections::VecDeque;
    include!("completion_queue.rs");
    macro_rules! documented {
        ($f0:item $f1:item $f2:item) => {
            /// Append a finished key and return the parent waker to notify.
            $f0
            /// Take the oldest finished key.
            $f1
            /// Take the oldest finished key, or register `next` if there is none.
            /// Returns the key and a waker that was displaced or not needed.
            $f2
        };
    }
    completion_steps!(documented);
}

/// Withdrawable join ownership, distinct from a worker's completion right.
pub mod receipt {
    use super::join::Slot;
    include!("receipt.rs");
    macro_rules! documented {
        ($f0:item $f1:item $f2:item) => {
            /// Decide whether the worker can keep its registered waker. `Some(true)`
            /// keeps it, `Some(false)` skips the poll after cancellation, and None requires
            /// a new waker.
            $f0
            /// Decide how to register an observer. Returns whether to keep the current
            /// registration and whether to clone a waker and check again.
            $f1
            /// Take the handle once the observed slot is no longer waiting.
            $f2
        };
    }
    receipt_steps!(documented);
}
