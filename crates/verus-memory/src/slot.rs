use super::sync::{Arc, Mutex};

include!("transitions.rs");

macro_rules! rust_items {
    ($($item:item)*) => { $($item)* };
}
slot_transitions!(rust_items);

/// A unique right to attempt publication. Dropping it closes an empty slot.
pub struct Publisher<T>(Option<Arc<Mutex<Slot<T>>>>);

/// A single receiving endpoint. Concurrent calls can take at most one value.
pub struct Receiver<T>(Arc<Mutex<Slot<T>>>);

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
        publish(&mut slot, value)
    }
}

impl<T> Drop for Publisher<T> {
    fn drop(&mut self) {
        if let Some(shared) = self.0.take() {
            let old = close(&mut shared.lock().unwrap());
            drop(old);
        }
    }
}

impl<T> Receiver<T> {
    /// Takes the published value at most once, closing the slot on success.
    pub fn try_take(&self) -> Result<T, TryTakeError> {
        let mut slot = self.0.lock().unwrap();
        take(&mut slot)
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        // Release the lock before running an arbitrary payload destructor.
        let old = close(&mut self.0.lock().unwrap());
        drop(old);
    }
}
