//! Committing the last representable revision also seals the event.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Return the revision, closure flag and whether publication succeeded.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.2 == (!closed && revision < u64::MAX),
        out.2 ==> out.0 == revision + 1,
        !out.2 ==> out.0 == revision,
        out.1 == (closed || out.0 == u64::MAX),
))]
pub(crate) fn advance(revision: u64, closed: bool) -> (u64, bool, bool) {
    if closed || revision == u64::MAX {
        (revision, true, false)
    } else {
        let next = revision + 1;
        (next, next == u64::MAX, true)
    }
}

/// An outer None means register or keep waiting. Some(None) is EOF.
#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(seen) <= revision,
    ensures
        *final(seen) == revision,
        *old(seen) < revision ==> out == Some(Some(revision)),
        *old(seen) == revision ==> out == (if closed { Some(None) } else { None }),
        out.is_none() ==> *old(seen) == *final(seen),
))]
pub(crate) fn observe(revision: u64, closed: bool, seen: &mut u64) -> Option<Option<u64>> {
    if *seen < revision {
        *seen = revision;
        Some(Some(revision))
    } else if closed {
        Some(None)
    } else {
        None
    }
}
