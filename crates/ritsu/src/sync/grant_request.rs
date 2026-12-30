//! Dispatch the detached selection, never a later lookup of its ticket.
#[cfg(verus_only)]
use super::Log;
use std::task::Waker;
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(
    with Tracked(log): Tracked<&mut Log>
    ensures final(log).calls == match selection {
        Some((_, w)) => old(log).calls.push(w),
        None => old(log).calls,
    },
))]
pub(super) fn request_grant(selection: Option<(u128, Waker)>) {
    if let Some((_, w)) = selection {
        #[cfg(verus_only)]
        proof_with! { Tracked(log) }
        super::wake_selected(w);
    }
}
