#[cfg(verus_only)]
use vstd::prelude::*;

// Publish the owner's result and move the entire observer set out
// in the same critical section. A late publisher cannot replace it.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        old(status).is_some() ==> out.is_none() && *final(status) == *old(status)
            && *final(waiters) == *old(waiters),
        old(status).is_none() ==> *final(status) == Some(result)
            && out == *old(waiters) && final(waiters).is_none(),
))]
pub(crate) fn exit_signal<R, T>(
    status: &mut Option<R>,
    waiters: &mut Option<T>,
    result: R,
) -> Option<T> {
    if status.is_some() {
        return None;
    }
    *status = Some(result);
    waiters.take()
}

// A callback cannot drive a wait that requires its own return.
#[cfg_attr(verus_only, verus_verify(dual_spec, open))]
#[cfg_attr(verus_only, verus_spec(blocked =>
    ensures owner ==> blocked,
        reaper && outstanding > 0 ==> blocked,
        !owner && (!reaper || outstanding == 0) ==> !blocked,
    returns self_wait(owner, reaper, outstanding)
    opens_invariants none
    no_unwind
))]
pub(crate) fn self_wait(owner: bool, reaper: bool, outstanding: usize) -> bool {
    owner || (reaper && outstanding != 0)
}
