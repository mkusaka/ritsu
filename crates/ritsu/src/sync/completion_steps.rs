//! Keep the private output guarded until completed work has been retired.
use super::SendInput;
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires clear.requires(()),
    ensures out == value, clear.ensures((), ()),
))]
pub(super) fn retire_ready<T, F: FnOnce()>(value: T, clear: F) -> T {
    let mut output = SendInput(Some(value));
    clear();
    output.take()
}
