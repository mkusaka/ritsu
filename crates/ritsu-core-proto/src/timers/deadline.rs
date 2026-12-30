//! The published deadline is a hint. The tree still compares the full instant.
#[cfg(verus_only)]
use super::{offset, ClockOps};
use super::{Duration, Instant, Publication, Store};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const NEVER: u64 = u64::MAX;

/// After publication, who needs an alarm rescan or a wake?
/// Another store's earlier timer can disappear before the waiter reads it.
#[cfg_attr(verus_only, verus_spec(out =>
    requires waiter.requires(()),
    ensures !first ==> out.is_none(),
        first ==> exists|role: Option<usize>| #[trigger] waiter.ensures((), role) &&
            out == (if role == current { None } else { role }),
))]
pub(crate) fn hasten(
    first: bool,
    current: Option<usize>,
    waiter: impl FnOnce() -> Option<usize>,
) -> Option<usize> {
    if !first {
        return None;
    }
    let role = waiter();
    if role == current {
        None
    } else {
        role
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == offset(begin, time), out < NEVER,
))]
fn after_begin(begin: Instant, time: Instant) -> u64 {
    let nanos = time.saturating_duration_since(begin).as_nanos();
    nanos.min((NEVER - 1) as u128) as u64
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures match due {
        Some(at) => out == offset(begin, at) && out < NEVER,
        None => out == NEVER,
    },
))]
pub(super) fn encode(begin: Instant, due: Option<Instant>) -> u64 {
    match due {
        Some(at) => after_begin(begin, at),
        None => NEVER,
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires old(p).valid(),
    ensures final(p).same(old(p)),
        match due {
            Some(at) => final(p).value() == offset(old(p).begin, at),
            None => final(p).value() == NEVER,
        },
))]
pub(super) fn publish(p: &mut Publication<'_>, due: Option<Instant>) {
    let first = encode(p.begin, due);
    if first != p.read() {
        p.write(first);
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (first <= offset(begin, now)),
        forall|due: Instant| first == #[trigger] offset(begin, due) && due <= now ==> out,
))]
pub(super) fn possibly_due(begin: Instant, first: u64, now: Instant) -> bool {
    first <= after_begin(begin, now)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires forall|j: int| 0 <= j < stores.len() && #[trigger] stores@[j].sample < NEVER
        ==> begin + stores@[j].sample <= u128::MAX,
    ensures
        forall|j: int| 0 <= j < stores.len() && #[trigger] stores@[j].sample < NEVER ==>
            out.is_some() && out.unwrap() <= begin + stores@[j].sample,
        out.is_some() ==> exists|j: int| 0 <= j < stores.len() && #[trigger] stores@[j].sample < NEVER
            && out.unwrap() == begin + stores@[j].sample,
))]
pub(super) fn first<U>(begin: Instant, stores: &[Store<U>]) -> Option<Instant> {
    let mut first = NEVER;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= stores.len(),
            forall|j: int| 0 <= j < i ==> first <= #[trigger] stores@[j].sample,
            first != NEVER ==> exists|j: int| 0 <= j < i && first == #[trigger] stores@[j].sample,
        decreases stores.len() - i,
    ))]
    while i < stores.len() {
        first = first.min(stores[i].read_first());
        i += 1;
    }
    if first == NEVER {
        None
    } else {
        begin.checked_add(Duration::from_nanos(first))
    }
}
