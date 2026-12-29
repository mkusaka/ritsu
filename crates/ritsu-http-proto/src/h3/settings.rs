//! Complete SETTINGS payloads. The static encoder needs no dynamic table limits.
use super::{varint, Error};
#[cfg(verus_only)]
use crate::*;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Validate all pairs, returning SETTINGS_MAX_FIELD_SECTION_SIZE if present.
/// At most 64 settings, including unknown ones. No peer-sized allocation.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == settings_result(input@, Seq::empty(), None),
))]
pub fn parse(input: &[u8]) -> Result<Option<u64>, Error> {
    let mut ids = [0u64; 64];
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
        if (2..=5).contains(&id) || duplicate(&ids[..count], id) {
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

#[cfg_attr(verus_only, verus_spec(r => ensures r == ids@.contains(id)))]
fn duplicate(ids: &[u64], id: u64) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= ids.len(), forall|j:int| 0 <= j < i ==> ids@[j] != id,
        decreases ids.len() - i,
    ))]
    while i < ids.len() {
        if ids[i] == id {
            return true;
        }
        i += 1;
    }
    false
}
