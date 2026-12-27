//! Guard ownership and direct lock access under exclusive access.
use super::restore;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Move the payload out of the guard before selecting a successor.
#[cfg_attr(verus_only, verus_spec(
    requires old(slot).is_none(), old(guard).is_some(),
    ensures *final(slot) == *old(guard), final(guard).is_none(),
))]
pub(super) fn restore_guard<T>(slot: &mut Option<T>, guard: &mut Option<T>) {
    restore(slot, guard.take().unwrap());
}

// A forgotten guard can permanently empty the slot. These accessors
// retain the public panic behavior in that case.
#[cfg_attr(verus_only, verus_spec(out =>
    requires slot.is_some(),
    ensures Some(*out) == *slot,
))]
pub(super) fn view_slot<T>(slot: &Option<T>) -> &T {
    slot.as_ref().unwrap()
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires old(slot).is_some(),
    ensures Some(*out) == *old(slot), Some(*final(out)) == *final(slot),
))]
pub(super) fn edit_slot<T>(slot: &mut Option<T>) -> &mut T {
    slot.as_mut().unwrap()
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires slot.is_some(),
    ensures Some(out) == slot,
))]
pub(super) fn take_slot<T>(slot: Option<T>) -> T {
    slot.unwrap()
}

/// Transfer both fields before suppressing the borrowed writer's destructor.
/// The owned writer must return its value before releasing the gate.
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(permit).is_some(), old(value).is_some(),
    ensures final(permit).is_none(), final(value).is_none(),
        out == (*old(permit), *old(value)),
))]
pub(super) fn transfer_writer<P, T>(
    permit: &mut Option<P>,
    value: &mut Option<T>,
) -> (Option<P>, Option<T>) {
    (permit.take(), value.take())
}

/// Remove the lock reference only when implicit field drop could double panic.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        if unwinding { final(owner).is_none() && out == *old(owner) }
        else { *final(owner) == *old(owner) && out.is_none() },
))]
pub(super) fn take_on_panic<L>(owner: &mut Option<L>, unwinding: bool) -> Option<L> {
    if unwinding {
        owner.take()
    } else {
        None
    }
}
