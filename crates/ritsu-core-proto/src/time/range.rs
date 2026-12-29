#[cfg(verus_only)]
use super::ClockOps;
use super::{Duration, Instant, CENTURY};
#[cfg(verus_only)]
use vstd::prelude::*;

/// A time beyond the range ends after a century, or at the last representable instant.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out >= begin,
        out == if begin + after <= u128::MAX { begin + after }
            else if begin + CENTURY <= u128::MAX { begin + CENTURY } else { u128::MAX as int },
))]
pub(crate) fn later(begin: Instant, after: Duration) -> Instant {
    match begin.checked_add(after) {
        Some(due) => due,
        None => far_future(begin),
    }
}

#[cold]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == if begin + CENTURY <= u128::MAX { begin + CENTURY } else { u128::MAX as int },
))]
fn far_future(begin: Instant) -> Instant {
    if let Some(due) = begin.checked_add(CENTURY) {
        return due;
    }
    // Only a clock already near its limit needs the search.
    let (mut low, mut high) = (Duration::from_nanos(0), CENTURY);
    let mut last = begin;
    #[cfg_attr(verus_only, verus_spec(
        invariant low < high <= CENTURY, last == begin + low, begin + high > u128::MAX,
        decreases high - low,
    ))]
    while high - low > Duration::from_nanos(1) {
        let mid = low + (high - low) / 2;
        if let Some(due) = begin.checked_add(mid) {
            low = mid;
            last = due;
        } else {
            high = mid;
        }
    }
    last
}
