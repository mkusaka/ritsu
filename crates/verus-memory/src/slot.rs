use super::sync::{Arc, Mutex};

include!("transitions.rs");

macro_rules! rust_items {
    ($($item:item)*) => { $($item)* };
}
slot_transitions!(rust_items);

/// Called after publication or abandonment, outside the slot lock.
/// Implementations must return normally. Receivers recheck the slot
/// after registering because notifications need not be buffered.
pub trait Observer {
    /// React to a possible change of the slot.
    fn notify(&self);
}
impl Observer for () {
    fn notify(&self) {}
}
struct Shared<T, O> {
    slot: Mutex<Slot<T>>,
    observer: O,
}

/// A unique right to attempt publication. Dropping it closes an empty slot.
pub struct Publisher<T, O: Observer = ()>(Option<Arc<Shared<T, O>>>);

/// A single receiving endpoint. Concurrent calls can take at most one value.
pub struct Receiver<T, O = ()>(Arc<Shared<T, O>>);

/// Creates a single-use publication slot. Neither endpoint can be cloned.
///
/// All decisions linearize under one mutex. Calls may contend on the lock
/// but never wait for the other endpoint to produce or consume a value.
pub fn oneshot<T>() -> (Publisher<T>, Receiver<T>) {
    observed(())
}

/// Store the observer alongside the slot in the same allocation.
pub fn observed<T, O: Observer>(observer: O) -> (Publisher<T, O>, Receiver<T, O>) {
    let slot = Arc::new(Shared {
        slot: Mutex::new(Slot::Empty),
        observer,
    });
    (Publisher(Some(Arc::clone(&slot))), Receiver(slot))
}

impl<T, O: Observer> Publisher<T, O> {
    /// Returns the original value if the receiver closed first.
    /// Success commits the value but does not guarantee consumption.
    pub fn publish(mut self, value: T) -> Result<(), T> {
        let shared = self.0.take().unwrap();
        let mut slot = shared.slot.lock().unwrap();
        let result = publish(&mut slot, value);
        drop(slot);
        shared.observer.notify();
        result
    }
}

impl<T, O: Observer> Drop for Publisher<T, O> {
    fn drop(&mut self) {
        if let Some(shared) = self.0.take() {
            let old = close(&mut shared.slot.lock().unwrap());
            drop(old);
            shared.observer.notify();
        }
    }
}

impl<T, O> Receiver<T, O> {
    /// The observer stored with the slot.
    pub fn observer(&self) -> &O {
        &self.0.observer
    }

    /// Takes the published value at most once, closing the slot on success.
    pub fn try_take(&self) -> Result<T, TryTakeError> {
        let mut slot = self.0.slot.lock().unwrap();
        take(&mut slot)
    }
}

impl<T, O> Drop for Receiver<T, O> {
    fn drop(&mut self) {
        // Release the lock before running an arbitrary payload destructor.
        let old = close(&mut self.0.slot.lock().unwrap());
        drop(old);
    }
}
