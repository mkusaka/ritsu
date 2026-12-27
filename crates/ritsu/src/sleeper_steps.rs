//! The condition, registration count and FIFO share the queue mutex.
//! Condvar wait releases it only after the receiver is enrolled.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Count a receiver only when a wait is still necessary.
#[cfg_attr(verus_only, verus_spec(joined =>
    requires !closed && used == 0 ==> *old(count) < usize::MAX,
    ensures
        joined == (!closed && used == 0),
        *final(count) == *old(count) + if joined { 1int } else { 0int },
))]
pub(super) fn enroll(count: &mut usize, used: usize, closed: bool) -> bool {
    if closed || used > 0 {
        false
    } else {
        *count += 1;
        true
    }
}

/// End this wait after reacquiring the queue lock, including a spurious return.
#[cfg_attr(verus_only, verus_spec(
    requires *old(count) > 0,
    ensures *final(count) + 1 == *old(count),
))]
pub(super) fn resume(count: &mut usize) {
    *count -= 1;
}

/// A notification may be delayed until after the queue lock is released.
#[cfg_attr(verus_only, verus_spec(notify => ensures notify == (count > 0)))]
pub(super) fn signal(count: usize) -> bool {
    count > 0
}
