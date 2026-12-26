//! Synchronous reference protocols for Ritsu's memory layer.
//!
//! This module uses standard synchronization. The abstract proof in
//! `proofs/publication.rs` does not verify this Rust implementation.
#![forbid(unsafe_code)]

use std::sync;

mod slot;
pub use slot::{oneshot, Publisher, Receiver, TryTakeError};
