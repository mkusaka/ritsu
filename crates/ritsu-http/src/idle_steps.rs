//! Expire the oldest prefix; transfer the newest remaining entry to one borrower.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out =>
    requires old(slot).is_some() ==> reusable.requires((&old(slot).unwrap(),)),
    ensures final(slot).is_none(), match *old(slot) {
        None => out.is_none(),
        Some(item) => reusable.ensures((&item,), out.is_some()) && (out.is_some() ==> out == Some(item)),
    },
))]
pub(super) fn take_reusable<T>(
    slot: &mut Option<T>,
    reusable: impl FnOnce(&T) -> bool,
) -> Option<T> {
    if let Some(item) = slot.take() {
        if reusable(&item) {
            return Some(item);
        }
    }
    None
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (local > 0 && total > 0)))]
pub(super) fn cache_enabled(local: usize, total: usize) -> bool {
    local != 0 && total != 0
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (count >= limit)))]
pub(super) fn full(count: usize, limit: usize) -> bool {
    count >= limit
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (age >= timeout)))]
pub(super) fn elapsed(age: u128, timeout: u128) -> bool {
    age >= timeout
}

#[cfg_attr(verus_only, verus_spec(
    requires limit > 0, old(queue)@.len() <= limit, make.requires(()),
    ensures
        final(queue)@.len() <= limit,
        make.ensures((), final(queue)@.last()),
        final(queue)@.len() > 0,
        old(removed)@ + old(queue)@.push(final(queue)@.last()) == final(removed)@ + final(queue)@,
        final(removed)@.len() == old(removed)@.len() + if old(queue)@.len() == limit { 1int } else { 0int },
))]
pub(super) fn insert<T>(
    queue: &mut VecDeque<T>,
    removed: &mut Vec<T>,
    limit: usize,
    make: impl FnOnce() -> T,
) {
    if full(queue.len(), limit) {
        removed.push(queue.pop_front().unwrap());
    }
    let item = make();
    queue.push_back(item);
    #[cfg(verus_only)]
    proof! {
        assert(old(removed)@ + old(queue)@.push(item) =~= removed@ + queue@);
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires
        forall|i: int| 0 <= i < old(queue)@.len() ==> expired.requires((&old(queue)@[i],)),
    ensures
        old(removed)@ + old(queue)@ == final(removed)@ + final(queue)@,
        old(removed)@.is_prefix_of(final(removed)@),
        old(removed)@.len() <= final(removed)@.len(),
        final(removed)@.len() + final(queue)@.len() == old(removed)@.len() + old(queue)@.len(),
        forall|i: int| old(removed)@.len() <= i < final(removed)@.len()
            ==> expired.ensures((&final(removed)@[i],), true),
        final(queue)@.len() > 0 ==> expired.ensures((&final(queue)@[0],), false),
))]
pub(super) fn expire<T>(
    queue: &mut VecDeque<T>,
    removed: &mut Vec<T>,
    expired: impl Fn(&T) -> bool,
) {
    let mut remaining = queue.len();
    #[cfg_attr(verus_only, verus_spec(
        invariant
            remaining == queue@.len(),
            old(removed)@.len() <= removed@.len(),
            removed@.len() + queue@.len() == old(removed)@.len() + old(queue)@.len(),
            old(removed)@ + old(queue)@ == removed@ + queue@,
            old(removed)@.is_prefix_of(removed@),
            forall|i: int| old(removed)@.len() <= i < removed@.len()
                ==> expired.ensures((&removed@[i],), true),
            forall|i: int| 0 <= i < queue@.len() ==> expired.requires((&queue@[i],)),
        decreases queue@.len(),
    ))]
    while remaining > 0 {
        if !expired(&queue[0]) {
            return;
        }
        removed.push(queue.pop_front().unwrap());
        remaining -= 1;
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    match out {
        Some(item) => old(queue)@ == final(queue)@.push(item),
        None => old(queue)@.len() == 0 && final(queue)@.len() == 0,
    },
))]
pub(super) fn checkout<T>(queue: &mut VecDeque<T>) -> Option<T> {
    queue.pop_back()
}
