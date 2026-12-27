//! Reservation tests shared by the ready preview and the retry path.
//! The lock owner supplies the sizes of the whole set and its prefix.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures
    available > reserved ==> out == available - reserved,
    available <= reserved ==> out == 0,
    out > 0 <==> available > reserved,
))]
pub(super) fn unreserved(available: usize, reserved: usize) -> usize {
    available.saturating_sub(reserved)
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures out == (available > older)))]
pub(super) fn admits(available: usize, older: usize) -> bool {
    available > older
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (first.is_some() && first.unwrap() < restored),
))]
pub(super) fn earlier_waiter(first: Option<u128>, restored: u128) -> bool {
    matches!(first, Some(id) if id < restored)
}
