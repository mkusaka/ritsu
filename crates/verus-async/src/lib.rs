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

/// Single-owner join transitions. Waker callbacks are the caller's responsibility.
pub mod join {
    include!("join.rs");
    join_transitions!(rust_items);
}

/// Registration and notification transfer for a single waiting observer.
pub mod waiter {
    include!("waiter.rs");
    waiter_transitions!(rust_items);
}

/// Cooperative work accounting. The boolean means that the caller must
/// arrange a future poll and return Pending without starting the operation.
pub mod budget {
    include!("budget.rs");
    budget_steps!(rust_items);
}

/// Worker registration and paired inbox accounting at serialized action boundaries.
pub mod remote {
    use super::join::{finish, Slot};
    include!("remote.rs");
    remote_steps!(rust_items);
}

include!("cancellation.rs");

/// FIFO completion announcements with one cancellation-safe parent waiter.
pub mod completion_queue {
    use std::collections::VecDeque;
    include!("completion_queue.rs");
    completion_steps!(rust_items);
}

/// Withdrawable join ownership, distinct from a worker's completion right.
pub mod receipt {
    use super::join::Slot;
    include!("receipt.rs");
    receipt_steps!(rust_items);
}
