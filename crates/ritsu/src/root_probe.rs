//! Do not dispatch based on the relaxed hint or sleep without
//! a final queue check under the mutex.
use crate::hint_steps::{miss_count, probe_limit};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Default)]
pub(super) enum OwnerWait {
    #[default]
    Running,
    Probing,
    Parked,
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.0 == (mode == OwnerWait::Probing), out.1 == (mode == OwnerWait::Parked),
))]
pub(super) fn announce(mode: OwnerWait) -> (bool, bool) {
    match mode {
        OwnerWait::Running => (false, false),
        OwnerWait::Probing => (true, false),
        OwnerWait::Parked => (false, true),
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (if misses < 32 {budget} else {0u16}),
))]
pub(super) fn spin_allowance(budget: u16, misses: u16) -> u16 {
    if probe_limit(misses) > 1 {
        budget
    } else {
        0
    }
}

#[cfg_attr(verus_only, verus_spec(ok =>
    ensures
        ok == (root || nonempty), ok ==> *final(misses) == 0,
        *final(misses) < 16384,
        !ok && *old(misses) < 16383 ==> *final(misses) == *old(misses) + 1,
        !ok && *old(misses) >= 16383 ==> *final(misses) == 0,
))]
pub(super) fn recheck(misses: &mut u16, root: bool, nonempty: bool) -> bool {
    if root || nonempty {
        *misses = 0;
        true
    } else {
        *misses = miss_count(*misses);
        false
    }
}
