//! Advisory probes never authorize a commit or a blocking wait.
//! The channel and owner share the same bounded backoff counter.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (if misses < 32 {128u16} else {1u16}),
))]
pub(super) fn probe_limit(misses: u16) -> u16 {
    if misses < 32 {
        128
    } else {
        1
    }
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        left > 0 ==> out < left,
        sending != occupied || left == 0 ==> out == 0,
        sending == occupied && left > 0 ==> out + 1 == left,
))]
pub(super) fn probe_again(left: u16, sending: bool, occupied: bool) -> u16 {
    if left == 0 || sending != occupied {
        0
    } else {
        left - 1
    }
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out < 16384, misses < 16383 ==> out == misses + 1, misses >= 16383 ==> out == 0,
))]
pub(super) fn miss_count(misses: u16) -> u16 {
    if misses >= 16383 {
        0
    } else {
        misses + 1
    }
}
