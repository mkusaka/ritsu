use std::cell::UnsafeCell;

// SAFETY: the caller owns the successful transition to BUSY and must
// publish the new state only after this move. No reference can escape.
#[allow(unsafe_code)]
unsafe fn replace_cell<T>(cell: &UnsafeCell<Option<T>>, next: Option<T>) -> Option<T> {
    // SAFETY: the exclusive claim covers the entire raw replacement.
    unsafe { cell.get().replace(next) }
}

include!("atomic_slot_impl.rs");

#[test]
#[cfg(target_has_atomic = "64")]
fn leased_swap_restores_an_unexpected_tag_before_rejection() {
    let slot = LeasedSlot::default();
    assert_eq!(slot.exchange(None), Err(None));
    assert_eq!(slot.exchange(Some(Box::new(1))), Ok(None));
    assert_eq!(slot.exchange(Some(Box::new(2))), Err(Some(Box::new(2))));
    assert_eq!(slot.exchange(None), Ok(Some(Box::new(1))));
    assert_eq!(slot.exchange(Some(Box::new(3))), Ok(None));
    assert_eq!(slot.exchange(None), Ok(Some(Box::new(3))));
}
