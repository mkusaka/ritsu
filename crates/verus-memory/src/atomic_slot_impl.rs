use super::sync::atomic::{AtomicU8, Ordering};
include!("atomic_slot_steps.rs");

/// One inline, nonblocking transfer slot. Operations try once and may
/// fail while a competing caller is moving the value. A failed push
/// returns the caller's original value. A failed pop returns None.
///
/// A suspended successful claimant can delay reuse of this slot. No
/// guard, reference, allocation or callback escapes a successful claim.
pub struct AtomicSlot<T> {
    state: AtomicU8,
    data: UnsafeCell<Option<T>>,
}

// SAFETY: the sole cell access follows a successful EMPTY or FULL to
// BUSY CAS. Other callers cannot claim BUSY. The following release store
// publishes the finished transfer to the next acquiring claim. No
// user code runs inside a claim, and no cell reference is exposed.
// The payload only crosses threads by ownership transfer.
#[allow(unsafe_code)]
unsafe impl<T: Send> Sync for AtomicSlot<T> {}

// No borrowed payload or user callback crosses the atomic transition.
// Callers can only unwind before the claim or after publication.
impl<T> std::panic::RefUnwindSafe for AtomicSlot<T> {}

macro_rules! slot_methods {
    ($empty:item $full:item $busy:item $exchange:item) => {
        $empty $full $busy
        impl<T> AtomicSlot<T> {
            #[allow(unsafe_code)]
            $exchange
        }
    };
}
atomic_slot_steps!(slot_methods);

impl<T> Default for AtomicSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> AtomicSlot<T> {
    pub fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            data: UnsafeCell::new(None),
        }
    }
}

macro_rules! expose_slot {
    ($push:item $pop:item) => {
        impl<T> AtomicSlot<T> {
            /// Store a value if the slot is empty and not currently claimed.
            $push
            /// Take the value once, or return None on an empty or busy slot.
            $pop
        }
    };
}
atomic_slot_api!(expose_slot);
