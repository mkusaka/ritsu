
use loom::cell::UnsafeCell;
unsafe fn replace_cell<T>(cell: &UnsafeCell<Option<T>>, next: Option<T>) -> Option<T> {
    // SAFETY: the same BUSY claim as production covers this replacement.
    cell.with_mut(|addr| unsafe { addr.replace(next) })
}
include!("../../../src/atomic_slot_impl.rs");
