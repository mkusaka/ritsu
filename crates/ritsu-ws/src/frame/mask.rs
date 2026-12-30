#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
    pub open spec fn masked(b: Seq<u8>, key: [u8; 4], offset: int) -> Seq<u8> {
        Seq::new(b.len(), |i: int| b[i] ^ key@[(offset + i) % 4])
    }
}

/// The key as it applies from this position of the payload.
#[cfg_attr(verus_only, verus_spec(r => ensures
    forall|i: int| 0 <= i < 4 ==> #[trigger] r@[i] == key@[(offset + i) % 4]
))]
pub(super) fn turned(key: [u8; 4], offset: usize) -> [u8; 4] {
    let k = offset % 4;
    [key[k], key[(k + 1) % 4], key[(k + 2) % 4], key[(k + 3) % 4]]
}

#[inline]
#[cfg_attr(verus_only, verus_spec(ensures final(bytes)@ == masked(old(bytes)@, key, 0)))]
fn xor(bytes: &mut [u8], key: [u8; 4]) {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(), bytes.len() == old(bytes).len(),
            forall|j: int| 0 <= j < bytes.len() ==> #[trigger] bytes@[j] ==
                if j < i { old(bytes)@[j] ^ key@[j % 4] } else { old(bytes)@[j] },
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() {
        bytes[i] ^= key[i % 4];
        i += 1;
    }
    #[cfg(verus_only)]
    proof! { assert(bytes@ =~= masked(old(bytes)@, key, 0)); }
}

/// XOR `bytes` with the key. `offset` is the position of the first byte within
/// the payload. Applying the same key again restores the input.
#[cfg_attr(verus_only, verus_spec(ensures final(bytes)@ == masked(old(bytes)@, key, offset as int)))]
pub fn apply_mask(key: [u8; 4], offset: usize, bytes: &mut [u8]) {
    let phase = turned(key, offset);
    blocks(phase, bytes);
    #[cfg(verus_only)]
    proof! { assert(masked(old(bytes)@, phase, 0) =~= masked(old(bytes)@, key, offset as int)); }
}

#[inline]
#[cfg_attr(verus_only, verus_spec(ensures final(bytes)@ == masked(old(bytes)@, phase, 0)))]
fn blocks(phase: [u8; 4], bytes: &mut [u8]) {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(), i % 4 == 0, bytes.len() == old(bytes).len(),
            bytes@.take(i as int) == masked(old(bytes)@, phase, 0).take(i as int),
            bytes@.skip(i as int) == old(bytes)@.skip(i as int),
        decreases bytes.len() - i,
    ))]
    // Hoist the last valid start so the slice needs no second bounds check.
    while bytes.len() >= 16 && i <= bytes.len() - 16 {
        #[cfg(verus_only)]
        proof_decl! { let ghost start = i as int; let ghost original = old(bytes)@; }
        #[cfg(verus_only)]
        proof! {
            assert(bytes@.skip(start + 16) =~= bytes@.skip(start).skip(16));
            assert(original.skip(start + 16) =~= original.skip(start).skip(16));
            assert(bytes@.subrange(start, start + 16) =~= original.subrange(start, start + 16));
            assert(masked(original.subrange(start, start + 16), phase, 0) =~=
                masked(original, phase, 0).subrange(start, start + 16));
        }
        xor(&mut bytes[i..i + 16], phase);
        i += 16;
        #[cfg(verus_only)]
        proof! {
            assert(bytes@.take(i as int) =~= masked(original, phase, 0).take(i as int));
            assert(bytes@.skip(i as int) =~= original.skip(i as int));
        }
    }
    #[cfg(verus_only)]
    proof! { assert(masked(bytes@.skip(i as int), phase, 0) =~= masked(old(bytes)@, phase, 0).skip(i as int)); }
    xor(&mut bytes[i..], phase);
    #[cfg(verus_only)]
    proof! {
        assert(bytes@ =~= masked(old(bytes)@, phase, 0));
    }
}

/// Append once so the vector capacity check stays outside the mask loop.
#[cfg_attr(verus_only, verus_spec(ensures final(out)@ == old(out)@ + masked(bytes@, key, 0)))]
pub(super) fn extend_masked(out: &mut Vec<u8>, key: [u8; 4], bytes: &[u8]) {
    let start = out.len();
    out.extend_from_slice(bytes);
    blocks(key, &mut out.as_mut_slice()[start..]);
    #[cfg(verus_only)]
    proof! { assert(out@ =~= old(out)@ + masked(bytes@, key, 0)); }
}
