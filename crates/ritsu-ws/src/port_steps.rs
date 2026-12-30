//! Mutex-protected transfers and the notifications after unlock.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(r => ensures r == *old(slot), final(slot).is_none()))]
pub(super) fn take_port<P>(slot: &mut Option<P>) -> Option<P> {
    slot.take()
}

#[cfg_attr(verus_only, verus_spec(requires old(slot).is_none(), old(held).is_some(),
    ensures *final(slot) == *old(held), final(held).is_none()))]
pub(super) fn restore_port<P>(slot: &mut Option<P>, held: &mut Option<P>) {
    *slot = held.take();
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r == (!stopped && done.is_some() && (pending || !done.unwrap()))))]
pub(super) fn has_residue(stopped: bool, done: Option<bool>, pending: bool) -> bool {
    !stopped && matches!(done, Some(finished) if pending || !finished)
}

#[cfg(verus_only)]
verus! {
pub uninterp spec fn wakes<S>(s: S) -> Seq<bool>;
pub uninterp spec fn observed<S>(s: S) -> bool;
pub uninterp spec fn changes<S>(s: S) -> nat;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Signals: Sized {
    #[cfg_attr(verus_only, verus_spec(ensures changes(*final(self)) == changes(*old(self)) + 1))]
    fn changed(&mut self);
    #[cfg_attr(verus_only, verus_spec(ensures wakes(*final(self)) == wakes(*old(self)).push(false)))]
    fn released(&mut self);
    #[cfg_attr(verus_only, verus_spec(ensures wakes(*final(self)) == wakes(*old(self)).push(true)))]
    fn residue(&mut self);
    #[cfg_attr(verus_only, verus_spec(r => ensures r == observed(*self)))]
    fn pending(&self) -> bool;
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == (deadline_changed || before != after)))]
pub(super) fn stale(deadline_changed: bool, before: bool, after: bool) -> bool {
    deadline_changed || before != after
}

#[cfg_attr(verus_only, verus_spec(ensures
    changes(*final(s)) == changes(*old(s)) + ((deadline_changed || before != after) as int)))]
pub(super) fn signal_change<S: Signals>(
    s: &mut S,
    deadline_changed: bool,
    before: bool,
    after: bool,
) {
    if stale(deadline_changed, before, after) {
        s.changed();
    }
}

#[cfg_attr(verus_only, verus_spec(ensures exists|mid:S|
    wakes(mid) == wakes(*old(s)).push(false) &&
    wakes(*final(s)) == if #[trigger] observed(mid) { wakes(mid).push(true) } else { wakes(mid) }))]
pub(super) fn release<S: Signals>(s: &mut S) {
    s.released();
    #[cfg(verus_only)]
    proof_decl! { let ghost mid = *s; }
    if s.pending() {
        s.residue();
    }
    #[cfg(verus_only)]
    proof! { assert(wakes(*s) == if observed(mid) { wakes(mid).push(true) } else { wakes(mid) }); }
}
