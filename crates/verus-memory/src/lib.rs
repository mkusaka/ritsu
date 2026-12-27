//! Synchronous reference protocols for Ritsu's memory layer.
//!
//! Verus checks the generic slot transitions in `proofs/publication.rs`.
//! The surrounding standard synchronization and endpoint wrappers are trusted.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::sync;

mod slot;
pub use slot::{observed, oneshot, Observer, Publisher, Receiver};
#[doc(hidden)]
pub mod transitions;
pub use transitions::TryTakeError;

#[cfg(target_has_atomic = "64")]
/// Experimental bounded FIFO for byte-sized tickets. No borrowed payloads.
/// Producers must close explicitly. An empty queue without producers still
/// reports Empty until closed.
pub mod tickets;

mod deque;
mod storage;
pub use deque::{AdmissionDeque, Ring, StealDeque};
pub use storage::{Arena, Key};
mod strong;
pub use strong::Strong;
mod weak;
pub use weak::{StrongWithWeak, Weak};
mod slab;
pub use slab::{ConcurrentSlab, Lease};

#[cfg(target_has_atomic = "64")]
mod box_queue;
#[cfg(target_has_atomic = "64")]
pub use box_queue::{BoxQueue, IndexQueue};

#[cfg(target_has_atomic = "8")]
mod atomic_slot;
#[cfg(target_has_atomic = "8")]
pub use atomic_slot::AtomicSlot;

#[cfg(all(target_has_atomic = "64", target_has_atomic = "8"))]
macro_rules! inline_queue_items {
    ($($item:item)*) => { $($item)* };
}
#[cfg(all(target_has_atomic = "64", target_has_atomic = "8"))]
mod inline_queue;
#[cfg(all(target_has_atomic = "64", target_has_atomic = "8"))]
pub use inline_queue::InlineQueue;

mod shard;
pub use shard::{ShardedKey, ShardedSlab};

mod wheel;
pub use wheel::TimingWheel;

#[test]
fn failed_second_retain_releases_the_anchor() {
    weak::check_partial_clone(false);
}

#[test]
fn failed_upgrade_releases_the_provisional_anchor_and_recovers_poison() {
    weak::check_partial_clone(true);
}

#[test]
fn upgrade_overtakes_a_pending_final_release() {
    weak::check_takeover();
}
