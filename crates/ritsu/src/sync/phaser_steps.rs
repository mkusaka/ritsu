//! A terminal phase cannot accept stale arrivals.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == (phase < u64::MAX && *old(parties) < usize::MAX),
        *final(parties) == *old(parties) + if ok { 1int } else { 0int },
))]
pub(super) fn enroll(phase: u64, parties: &mut usize) -> bool {
    if phase == u64::MAX || *parties == usize::MAX {
        return false;
    }
    *parties += 1;
    true
}

#[cfg_attr(verus_only, verus_spec(advanced =>
    requires *old(arrived) < *old(parties),
        *old(seat) == Some(*old(phase)) ==> *old(arrived) > 0,
        *old(phase) == u64::MAX ==> *old(arrived) == 0 && *old(seat) != Some(u64::MAX),
    ensures
        *final(phase) == *old(phase) + if advanced { 1int } else { 0int },
        *final(parties) == *old(parties) - if leave { 1int } else { 0int },
        *final(parties) > 0 ==> *final(arrived) < *final(parties),
        *final(parties) == 0 || *final(phase) == u64::MAX ==> *final(arrived) == 0,
        *final(seat) == (if leave { None } else if old(seat).is_none() && *old(phase) != u64::MAX {
            Some(*old(phase))
        } else { *old(seat) }),
        {
            let count = if leave && *old(seat) == Some(*old(phase)) { *old(arrived) - 1 }
                else if !leave && old(seat).is_none() && *old(phase) < u64::MAX { *old(arrived) + 1 }
                else { *old(arrived) as int };
            advanced == (*old(phase) < u64::MAX && count == *final(parties))
                && *final(arrived) == if advanced { 0int } else { count }
        },
))]
pub(super) fn phase_step(
    phase: &mut u64,
    parties: &mut usize,
    arrived: &mut usize,
    seat: &mut Option<u64>,
    leave: bool,
) -> bool {
    if leave {
        *parties -= 1;
        if *seat == Some(*phase) {
            *arrived -= 1;
        }
        *seat = None;
    } else if seat.is_none() && *phase != u64::MAX {
        *seat = Some(*phase);
        *arrived += 1;
    } else {
        return false;
    }
    if *phase != u64::MAX && *arrived == *parties {
        *arrived = 0;
        *phase += 1;
        true
    } else {
        false
    }
}
