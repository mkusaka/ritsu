//! The delivery guard owns the pool reference until an acquired permit
//! or a completed notification takes it. A pending poll retains it.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok==(free>0),
))]
pub(super) fn free_turn(free: usize) -> bool {
    free > 0
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires old(source).is_some(),
    ensures if ready {out==*old(source) && final(source).is_none()}
        else {out.is_none() && *final(source)==*old(source)},
))]
pub(super) fn stage_lease<P>(source: &mut Option<P>, ready: bool) -> Option<P> {
    if ready {
        source.take()
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires old(delivery).is_some(),
    ensures Some(out)==*old(delivery),final(delivery).is_none(),
))]
pub(super) fn commit_lease<P>(delivery: &mut Option<P>) -> P {
    delivery.take().unwrap()
}
