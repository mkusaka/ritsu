//! The shared worker's due look and the observation of one awake peer.
use super::Instant;
#[cfg(verus_only)]
use vstd::prelude::*;

/// A due shared-queue worker must patrol; a not-due worker retains its deadline.
#[inline(always)]
#[cfg_attr(verus_only, verus_spec(look => ensures look == (now >= deadline)))]
pub(super) fn after_nap(now: Instant, deadline: Instant) -> bool {
    now >= deadline
}

/// A second eligible look at the same turn must try to take the waiting work.
#[inline(always)]
#[cfg_attr(verus_only, verus_spec(stuck => ensures
    stuck == (*old(seen) == Some(turn)), *final(seen) == Some(turn),
))]
pub(super) fn note_turn(seen: &mut Option<u32>, turn: u32) -> bool {
    let before = *seen;
    *seen = Some(turn);
    matches!(before, Some(before) if before == turn)
}
