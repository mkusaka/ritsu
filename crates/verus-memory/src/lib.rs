//! Synchronous reference protocols for Ritsu's memory layer.
//!
//! Verus checks the generic slot transitions in `proofs/publication.rs`.
//! The surrounding standard synchronization and endpoint wrappers are trusted.
#![forbid(unsafe_code)]

use std::sync;

mod slot;
pub use slot::{oneshot, Publisher, Receiver, TryTakeError};
