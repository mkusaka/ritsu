use std::cell::UnsafeCell;

// SAFETY: the caller owns the successful transition to BUSY and must
// publish the new state only after this move. No reference can escape.
#[allow(unsafe_code)]
unsafe fn replace_cell<T>(cell: &UnsafeCell<Option<T>>, next: Option<T>) -> Option<T> {
    // SAFETY: the exclusive claim covers the entire raw replacement.
    unsafe { cell.get().replace(next) }
}

include!("atomic_slot_impl.rs");
