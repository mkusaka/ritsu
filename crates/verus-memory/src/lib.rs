//! Synchronous reference protocols for Ritsu's memory layer.
//!
//! This module uses standard synchronization. The abstract proof in
//! `proofs/publication.rs` does not verify this Rust implementation.
#![forbid(unsafe_code)]

use std::mem;
use std::sync::{Arc, Mutex};

enum Slot<T> {
    Empty,
    Full(T),
    Closed,
}

/// A unique right to attempt publication. Dropping it closes an empty slot.
pub struct Publisher<T>(Option<Arc<Mutex<Slot<T>>>>);

/// A single receiving endpoint. Concurrent calls can take at most one value.
pub struct Receiver<T>(Arc<Mutex<Slot<T>>>);

#[derive(Debug, PartialEq, Eq)]
pub enum TryTakeError {
    /// The publisher may still commit a value.
    Empty,
    /// The publisher abandoned the slot or the result was already taken.
    Closed,
}

/// Creates a single-use publication slot. Neither endpoint can be cloned.
///
/// All decisions linearize under one mutex. Calls may contend on the lock
/// but never wait for the other endpoint to produce or consume a value.
pub fn oneshot<T>() -> (Publisher<T>, Receiver<T>) {
    let slot = Arc::new(Mutex::new(Slot::Empty));
    (Publisher(Some(Arc::clone(&slot))), Receiver(slot))
}

impl<T> Publisher<T> {
    /// Returns the original value if the receiver closed first.
    /// Success commits the value but does not guarantee consumption.
    pub fn publish(mut self, value: T) -> Result<(), T> {
        let shared = self.0.take().unwrap();
        let mut slot = shared.lock().unwrap();
        if matches!(*slot, Slot::Empty) {
            *slot = Slot::Full(value);
            Ok(())
        } else {
            Err(value)
        }
    }
}

impl<T> Drop for Publisher<T> {
    fn drop(&mut self) {
        if let Some(shared) = self.0.take() {
            *shared.lock().unwrap() = Slot::Closed;
        }
    }
}

impl<T> Receiver<T> {
    /// Takes the published value at most once, closing the slot on success.
    pub fn try_take(&self) -> Result<T, TryTakeError> {
        let mut slot = self.0.lock().unwrap();
        match mem::replace(&mut *slot, Slot::Closed) {
            Slot::Empty => {
                *slot = Slot::Empty;
                Err(TryTakeError::Empty)
            }
            Slot::Full(value) => Ok(value),
            Slot::Closed => Err(TryTakeError::Closed),
        }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        // Release the lock before running an arbitrary payload destructor.
        let old = mem::replace(&mut *self.0.lock().unwrap(), Slot::Closed);
        drop(old);
    }
}
