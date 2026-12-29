//! Complete SETTINGS payloads. The static encoder needs no dynamic table limits.
use super::{varint, Error};
#[cfg(verus_only)]
use crate::*;
#[cfg(verus_only)]
use vstd::prelude::*;

// The verifier's array-repeat helper has no no_unwind contract.
#[cfg_attr(verus_only, verus_verify)]
const EMPTY: [u64; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// Validate all pairs, returning SETTINGS_MAX_FIELD_SECTION_SIZE if present.
/// At most 64 settings, including unknown ones. No peer-sized allocation.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == settings_result(input@, Seq::empty(), None),
    no_unwind
))]
pub fn parse(input: &[u8]) -> Result<Option<u64>, Error> {
    let mut ids = EMPTY;
    let mut count = 0;
    let mut limit = None;
    let mut rest = input;
    #[cfg(verus_only)]
    proof! { assert(ids@.take(0) =~= Seq::<u64>::empty()); }
    #[cfg_attr(verus_only, verus_spec(
        invariant count <= 64,
            settings_result(input@, Seq::empty(), None) == settings_result(rest@, ids@.take(count as int), limit),
        decreases rest.len(),
    ))]
    while !rest.is_empty() {
        if count == 64 {
            return Err(Error::ExcessiveLoad);
        }
        let Some((id, after_id)) = varint::decode(rest) else {
            return Err(Error::Frame);
        };
        let Some((n, after_pair)) = varint::decode(after_id) else {
            return Err(Error::Frame);
        };
        if matches!(id, 2..=5) || duplicate(&ids, count, id) {
            return Err(Error::Settings);
        }
        if id == 6 {
            limit = Some(n);
        }
        #[cfg(verus_only)]
        proof_decl! { let ghost seen = ids@.take(count as int); }
        ids[count] = id;
        #[cfg(verus_only)]
        proof! {
            assert(ids@.take(count+1) =~= seen.push(id));
        }
        count += 1;
        rest = after_pair;
    }
    Ok(limit)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires count <= 64,
    ensures r == ids@.take(count as int).contains(id),
    no_unwind
))]
fn duplicate(ids: &[u64; 64], count: usize, id: u64) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= count <= 64, forall|j:int| 0 <= j < i ==> ids@.take(count as int)[j] != id,
        decreases count - i,
    ))]
    while i < count {
        if ids[i] == id {
            #[cfg(verus_only)]
            proof! { assert(ids@.take(count as int)[i as int] == id); }
            return true;
        }
        i += 1;
    }
    false
}
