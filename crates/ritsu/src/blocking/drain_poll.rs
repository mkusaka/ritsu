//! A drain may migrate onto the thread it needs to finish.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires !blocked ==> poll.requires(()),
    ensures if blocked {
        out.is_none()
    } else {
        out.is_some() && poll.ensures((), out.unwrap())
    },
))]
pub(crate) fn poll_unless_blocked<T>(blocked: bool, poll: impl FnOnce() -> T) -> Option<T> {
    if blocked {
        None
    } else {
        Some(poll())
    }
}
