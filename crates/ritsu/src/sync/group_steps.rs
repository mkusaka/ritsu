//! Pending registrations identify a barrier round. The last arrival
//! detaches the round, then subsequent rounds use fresh keys.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(ticket), final(ticket).is_none()))]
pub(super) fn leave_group(ticket: &mut Option<u128>) -> Option<u128> {
    ticket.take()
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires target > 0,
    ensures out == (!registered && queued + 1 == target),
))]
pub(super) fn arrives_last(queued: usize, target: usize, registered: bool) -> bool {
    !registered && queued == target - 1
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (*old(remaining) < usize::MAX),
        *final(remaining) == *old(remaining) + (if out { 1int } else { 0int }),
))]
pub(super) fn add_work(remaining: &mut usize) -> bool {
    if *remaining == usize::MAX {
        return false;
    }
    *remaining += 1;
    true
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (*old(remaining) == 1),
        *final(remaining) + (if *old(remaining) > 0 { 1int } else { 0int }) == *old(remaining),
))]
pub(super) fn finish_work(remaining: &mut usize) -> bool {
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    *remaining == 0
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (registered || remaining == 0)))]
pub(super) fn work_ready(remaining: usize, registered: bool) -> bool {
    // poll_retry refreshes present observers before checking this hint.
    // A missing live key belongs to a completed generation.
    registered || remaining == 0
}
