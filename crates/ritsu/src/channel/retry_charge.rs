//! A listener that becomes ready immediately can retry in the same poll.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures !*final(first), out == (*old(first) && ready)))]
pub(super) fn observe(first: &mut bool, ready: bool) -> bool {
    let charge = *first && ready;
    *first = false;
    charge
}
