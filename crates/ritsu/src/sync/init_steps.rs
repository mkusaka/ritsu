//! The initializer rechecks publication under an owned FIFO permit.
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

// Only the owner of the initialization turn calls the factory. The
// occupied slot keeps the returned work pinned until completion or drop.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires init.requires(()),
    ensures out.is_some(), init.ensures((), out.unwrap()),
))]
pub(super) fn start_work<W, F: FnOnce() -> W>(init: F) -> Option<W> {
    Some(init())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Init {
    Read,
    Acquire,
    Run,
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures (out == Init::Read) == published, (out == Init::Run) == (!published && owns_turn),
        (out == Init::Acquire) == (!published && !owns_turn),
))]
pub(super) fn init_step(published: bool, owns_turn: bool) -> Init {
    if published {
        Init::Read
    } else if owns_turn {
        Init::Run
    } else {
        Init::Acquire
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires old(slot).is_none(),
    ensures *final(slot) == Some(candidate),
))]
pub(super) fn install_observer<T>(slot: &mut Option<T>, candidate: T) {
    *slot = Some(candidate);
}

#[cfg_attr(verus_only, verus_spec(out => ensures final(slot).is_none(), out == *old(slot)))]
pub(super) fn publish_observers<T>(slot: &mut Option<T>) -> Option<T> {
    slot.take()
}

#[cfg_attr(verus_only, verus_spec(
    requires btree_map_wf(old(single)),
    ensures btree_map_wf(final(single)), final(single)@ == match *selected {
        Some((id, _)) => old(single)@.insert(id, ()),
        None => old(single)@,
    },
))]
pub(super) fn grant_single<W>(single: &mut BTreeMap<u128, ()>, selected: &Option<(u128, W)>) {
    if let Some((ticket, _)) = selected {
        single.insert(*ticket, ());
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(single)),
    ensures btree_map_wf(final(single)), final(single)@ == old(single)@.remove(id),
        out == if old(single)@.contains_key(id) { 0u128 } else { end },
))]
pub(super) fn finish_single(single: &mut BTreeMap<u128, ()>, id: u128, end: u128) -> u128 {
    if single.remove(&id).is_some() {
        0
    } else {
        end
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (selected && broadcast_end <= ticket)))]
pub(super) fn redirect(selected: bool, ticket: u128, broadcast_end: u128) -> bool {
    selected && ticket >= broadcast_end
}
