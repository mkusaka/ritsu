//! Retiring a batch of requests whose completions may be missing.
//!
//! Slots before the cut belong to the kernel until a completion or a drain
//! returns them. Slots after it were never submitted. In the contracts,
//! `remaining` counts occupied slots. It is defined in proofs/specs/slots.rs.
use super::{after_drain, claim_completion, consumed_prefix, data_index, withdraw, witnessed};
#[cfg(verus_only)]
use super::{no_hidden, remaining};
#[cfg(verus_only)]
use vstd::prelude::*;

/// Release every flight of a submitted prefix once a drain is confirmed. Counts
/// the completions that never arrived. Other completions may have left holes.
#[cfg_attr(verus_only, verus_spec(count =>
    requires
        forall|j: int| 0 <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> release.requires((old(slots)@[j].unwrap(),)),
    ensures
        final(slots).len() == old(slots).len(),
        if confirmed {
            &&& count == remaining(old(slots)@, old(slots)@.len())
            &&& forall|j: int| 0 <= j < final(slots).len() ==> (#[trigger] final(slots)@[j]).is_none()
        } else {
            count == 0 && final(slots)@ == old(slots)@
        },
))]
pub fn retire_prefix<T, F: Fn(T)>(slots: &mut [Option<T>], confirmed: bool, release: F) -> usize {
    if !confirmed {
        return 0;
    }
    let mut i = 0usize;
    let mut retired = 0usize;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            confirmed,
            retired <= i <= slots.len(),
            slots.len() == old(slots).len(),
            retired == remaining(old(slots)@, i as nat),
            forall|j: int| 0 <= j < i ==> (#[trigger] slots@[j]).is_none(),
            forall|j: int| i <= j < slots.len() ==> #[trigger] slots@[j] == old(slots)@[j],
            forall|j: int| 0 <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
                ==> release.requires((old(slots)@[j].unwrap(),)),
        decreases slots.len() - i,
    ))]
    while i < slots.len() {
        if let Some(value) = after_drain(&mut slots[i], confirmed) {
            release(value);
            retired += 1;
        }
        i += 1;
    }
    retired
}

/// How many slots the kernel may own. A queue that was never entered has no
/// submitted slots, however many entries were staged.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out <= n,
        out == if !entered { 0 } else if pending > n { n as int } else { n - pending },
))]
pub fn frozen_cut(n: usize, entered: bool, pending: usize) -> usize {
    if entered {
        consumed_prefix(n, pending)
    } else {
        0
    }
}

/// Release every flight from the cut on. The kernel never saw them.
#[cfg_attr(verus_only, verus_spec(
    requires
        cut <= old(slots).len(),
        forall|j: int| cut <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> release.requires((old(slots)@[j].unwrap(),)),
    ensures
        final(slots).len() == old(slots).len(),
        forall|j: int| 0 <= j < final(slots).len() ==>
            #[trigger] final(slots)@[j] == if j < cut { old(slots)@[j] } else { None },
))]
pub fn return_suffix<T, F: Fn(T)>(slots: &mut [Option<T>], cut: usize, release: F) {
    let mut i = cut;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            cut <= i <= slots.len(),
            slots.len() == old(slots).len(),
            forall|j: int| 0 <= j < slots.len() ==>
                #[trigger] slots@[j] == if cut <= j < i { None } else { old(slots)@[j] },
            forall|j: int| cut <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
                ==> release.requires((old(slots)@[j].unwrap(),)),
        decreases slots.len() - i,
    ))]
    while i < slots.len() {
        if let Some(value) = withdraw(&mut slots[i], i, cut) {
            release(value);
        }
        i += 1;
    }
}

/// Take the flight that a token names. The low byte only finds a candidate
/// slot. `tag` reads the full token of a flight, so a stale token takes nothing.
#[cfg_attr(verus_only, verus_spec(out =>
    requires forall|x: &T| #[trigger] tag.requires((x,)),
    ensures ({
        let i = token as int % 256;
        if i < old(batch).len() && old(batch)@[i].is_some() {
            exists|full: u64| {
                &&& #[trigger] tag.ensures((&old(batch)@[i].unwrap(),), full)
                &&& out == if full == token { old(batch)@[i] } else { None }
                &&& final(batch)@ =~= if full == token { old(batch)@.update(i, None) } else { old(batch)@ }
            }
        } else {
            out.is_none() && final(batch)@ == old(batch)@
        }
    }),
))]
pub fn claim_batch<T, F: Fn(&T) -> u64>(batch: &mut [Option<T>], token: u64, tag: F) -> Option<T> {
    let i = data_index(token);
    if i >= batch.len() {
        return None;
    }
    let expected = tag(batch[i].as_ref()?);
    claim_completion(&mut batch[i], expected, token)
}

/// Whether the kernel may still own a slot of the consumed prefix.
#[cfg_attr(verus_only, verus_spec(out =>
    requires consumed <= batch.len(),
    ensures out <==> remaining(batch@, consumed as nat) > 0,
))]
pub fn pending_prefix<T>(batch: &[Option<T>], consumed: usize) -> bool {
    #[cfg(verus_only)]
    proof! { no_hidden(batch@, consumed as nat); }
    let mut i = 0usize;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            i <= consumed <= batch.len(),
            remaining(batch@, consumed as nat) == 0 <==>
                forall|j: int| 0 <= j < consumed ==> (#[trigger] batch@[j]).is_none(),
            forall|j: int| 0 <= j < i ==> (#[trigger] batch@[j]).is_none(),
        decreases consumed - i,
    ))]
    while i < consumed {
        if batch[i].is_some() {
            return true;
        }
        i += 1;
    }
    false
}

/// Record a successful drain. Returns whether the completion was the marker,
/// which carries no request. A later completion cannot take the record back.
#[cfg_attr(verus_only, verus_spec(seen =>
    ensures
        seen == (armed && tag == u64::MAX && rc == 0),
        *final(confirmed) == (*old(confirmed) || seen),
))]
pub fn observe_marker(confirmed: &mut bool, armed: bool, tag: u64, rc: i32) -> bool {
    if witnessed(armed, tag, rc) {
        *confirmed = true;
        return true;
    }
    false
}
