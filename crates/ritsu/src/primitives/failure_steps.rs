//! Failures of user callbacks during a broadcast.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Keep the first failure to resume later. Returns a failure that has to be
/// dropped, because an earlier one is kept or the thread already unwinds.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        if unwinding || old(first).is_some() {
            *final(first) == *old(first) && out == Some(fault)
        } else {
            *final(first) == Some(fault) && out.is_none()
        },
))]
pub fn retain_failure<F>(first: &mut Option<F>, fault: F, unwinding: bool) -> Option<F> {
    if !unwinding && first.is_none() {
        *first = Some(fault);
        None
    } else {
        Some(fault)
    }
}
