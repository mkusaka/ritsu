//! Ownership decisions of the ring owner.
//!
//! One thread owns the queue. It uses no SQPOLL, and a token is unique for the
//! lifetime of one ring. A buffer returns to its owner after a completion with its
//! token, after a drain that proves the kernel is done, or if the kernel never
//! consumed its entry.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Take the flight if the completion carries its token.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        expected == received ==> out == *old(slot) && final(slot).is_none(),
        expected != received ==> out.is_none() && *final(slot) == *old(slot),
))]
pub fn claim_completion<T>(slot: &mut Option<T>, expected: u64, received: u64) -> Option<T> {
    if expected == received {
        slot.take()
    } else {
        None
    }
}

/// How many staged entries the kernel consumed. A failed enter may have
/// consumed a prefix. A malformed queue head must never authorize early
/// reclamation, so it counts as fully consumed.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out <= total,
        pending <= total ==> out + pending == total,
        pending > total ==> out == total,
))]
pub fn consumed_prefix(total: usize, pending: usize) -> usize {
    if pending <= total {
        total - pending
    } else {
        total
    }
}

/// Take back a flight that the kernel never consumed.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        index >= consumed ==> out == *old(slot) && final(slot).is_none(),
        index < consumed ==> out.is_none() && *final(slot) == *old(slot),
))]
pub fn withdraw<T>(slot: &mut Option<T>, index: usize, consumed: usize) -> Option<T> {
    if index >= consumed {
        slot.take()
    } else {
        None
    }
}

/// Whether a drain marker would order the whole batch.
#[cfg_attr(verus_only, verus_spec(ok => ensures ok <==> consumed == total && pending == 0))]
pub fn can_fence(total: usize, consumed: usize, pending: usize) -> bool {
    consumed == total && pending == 0
}

/// Whether a completion is the successful end of our own drain. No request
/// uses this token, so nothing else can discharge a missing completion.
#[cfg_attr(verus_only, verus_spec(ok =>
    ensures
        ok <==> armed && token == u64::MAX && result == 0,
))]
pub fn witnessed(armed: bool, token: u64, result: i32) -> bool {
    armed && token == u64::MAX && result == 0
}

/// Take a flight whose completion is missing, once a drain is confirmed.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        confirmed ==> out == *old(slot) && final(slot).is_none(),
        !confirmed ==> out.is_none() && *final(slot) == *old(slot),
))]
pub fn after_drain<T>(slot: &mut Option<T>, confirmed: bool) -> Option<T> {
    if confirmed {
        slot.take()
    } else {
        None
    }
}

/// The token of a slot. It never aliases an earlier batch or the token that is
/// reserved for draining. Returns None if the tokens or slots run out.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.is_some() <==> epoch < u64::MAX / 256 && index < 256,
        out.is_some() ==> out.unwrap() == epoch * 256 + index && out.unwrap() < u64::MAX,
))]
pub fn data_tag(epoch: u64, index: usize) -> Option<u64> {
    if epoch >= u64::MAX / 256 || index >= 256 {
        None
    } else {
        Some(epoch * 256 + index as u64)
    }
}

/// The slot that a token names.
#[cfg_attr(verus_only, verus_spec(out => ensures out == tag % 256, out<256))]
pub fn data_index(tag: u64) -> usize {
    (tag % 256) as usize
}

/// The drain marker of a batch. Only the exclusive owner can create `Queued`,
/// after it published the entry on an empty, frozen queue. `Armed` means that the
/// kernel consumed the entry.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Marker {
    Absent,
    Queued,
    Armed,
}

/// Count down scans of an armed marker. Returns whether to submit another one
/// now. Zero permanently disallows further replacements.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out == (armed && *old(scans) == 1),
        *final(scans) == if armed && *old(scans) > 0 { *old(scans)-1 } else { *old(scans) as int },
        out ==> *final(scans) == 0,
))]
pub fn replacement_due(armed: bool, scans: &mut u8) -> bool {
    if armed && *scans > 0 {
        *scans -= 1;
        *scans == 0
    } else {
        false
    }
}

/// Decide on a replacement marker. `Absent` asks `issue` for a fresh entry, and
/// `Queued` only for another enter.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        prior != Marker::Absent ==> first == Marker::Armed && *old(scans) == 0,
        first == Marker::Armed && *old(scans) == 1 ==> issue.requires((Marker::Absent,)),
        prior == Marker::Queued ==> issue.requires((Marker::Queued,)),
    ensures
        *final(scans) == if first == Marker::Armed && *old(scans) > 0 { *old(scans)-1 } else { *old(scans) as int },
        out != Marker::Absent ==> first == Marker::Armed && *final(scans) == 0,
        if first == Marker::Armed && *old(scans) == 1 {
            issue.ensures((Marker::Absent,), out)
        } else if prior == Marker::Queued {
            issue.ensures((Marker::Queued,), out)
        } else {
            out == prior
        },
))]
pub fn backup_step<F: FnOnce(Marker) -> Marker>(
    first: Marker,
    prior: Marker,
    scans: &mut u8,
    issue: F,
) -> Marker {
    if replacement_due(matches!(first, Marker::Armed), scans) {
        issue(Marker::Absent)
    } else if matches!(prior, Marker::Queued) {
        issue(Marker::Queued)
    } else {
        prior
    }
}

/// Follow a queued marker into the kernel. Only the sole queued marker
/// authorizes another enter. The queue is read again even after an error, which
/// may have consumed the entry.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        prior == Marker::Queued && pending == 1 ==> enter.requires(()),
    ensures
        prior == Marker::Absent ==> out == Marker::Absent,
        prior == Marker::Armed ==> out == Marker::Armed,
        prior == Marker::Queued && pending == 0 ==> out == Marker::Armed,
        prior == Marker::Queued && pending > 1 ==> out == Marker::Absent,
        prior == Marker::Queued && pending == 1 ==> {
            exists|depth:usize| #[trigger] enter.ensures((), depth) && (out == Marker::Armed <==> depth == 0) && (out == Marker::Queued <==> depth == 1)
        },
))]
pub fn advance_marker<F: FnOnce() -> usize>(prior: Marker, pending: usize, enter: F) -> Marker {
    let state = marker_state(prior, pending);
    if !matches!(state, Marker::Queued) {
        return state;
    }
    marker_state(state, enter())
}

/// What the number of queued entries says about the marker.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        (out == Marker::Armed) == (prior == Marker::Armed || (prior == Marker::Queued && pending == 0)),
        (out == Marker::Queued) == (prior == Marker::Queued && pending == 1),
        prior == Marker::Absent ==> out == Marker::Absent,
))]
pub fn marker_state(prior: Marker, pending: usize) -> Marker {
    match prior {
        Marker::Queued if pending == 0 => Marker::Armed,
        Marker::Queued if pending != 1 => Marker::Absent,
        _ => prior,
    }
}

/// Prepare the next request. Only a request that survives preparation occupies
/// a slot. Returns false if no token is left.
#[cfg_attr(verus_only, verus_spec(ok =>
    requires
        epoch < u64::MAX / 256 && old(batch).len() < 256 ==>
            prepare.requires((((epoch * 256 + old(batch).len()) as u64),)),
    ensures
        ok <==> epoch < u64::MAX / 256 && old(batch).len() < 256,
        !ok ==> final(batch)@ == old(batch)@,
        ok ==> {
            let tag = (epoch * 256 + old(batch).len()) as u64;
            let n = old(batch).len() as int;
            ||| final(batch)@ == old(batch)@ && prepare.ensures((tag,), None)
            ||| {
                &&& final(batch).len() == n + 1
                &&& final(batch)@[n].is_some()
                &&& final(batch)@ == old(batch)@.push(final(batch)@[n])
                &&& prepare.ensures((tag,), final(batch)@[n])
            }
        },
))]
pub fn stage_one<T, F: FnOnce(u64) -> Option<T>>(
    batch: &mut Vec<Option<T>>,
    epoch: u64,
    prepare: F,
) -> bool {
    let Some(tag) = data_tag(epoch, batch.len()) else {
        return false;
    };
    if let Some(flight) = prepare(tag) {
        batch.push(Some(flight));
    }
    true
}
