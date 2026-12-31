#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
pub(crate) use crate::wire_lemma::{cut, masked};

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
#[cfg_attr(verus_only, verus_verify(spinoff_prover))]
#[cfg_attr(verus_only, verus_spec(ensures final(bytes)@ == masked(old(bytes)@, phase, 0)))]
fn blocks(phase: [u8; 4], bytes: &mut [u8]) {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(), i % 4 == 0, bytes.len() == old(bytes).len(),
            bytes@.take(i as int) == masked(old(bytes)@, phase, 0).take(i as int),
            bytes@.skip(i as int) == old(bytes)@.skip(i as int),
        decreases bytes.len() - i,
    ))]
    // Hoist each last valid start so the slices need no second bounds check.
    while bytes.len() >= 16 && i <= bytes.len() - 16 {
        let width = if bytes.len() >= 64 && i <= bytes.len() - 64 {
            64
        } else {
            16
        };
        #[cfg(verus_only)]
        proof_decl! { let ghost start = i as int; let ghost original = old(bytes)@; }
        #[cfg(verus_only)]
        proof! {
            let end = start + width as int;
            assert(bytes@.skip(end) =~= bytes@.skip(start).skip(width as int));
            assert(original.skip(end) =~= original.skip(start).skip(width as int));
            assert(bytes@.subrange(start, end) =~= original.subrange(start, end));
            assert(masked(original.subrange(start, end), phase, 0) =~=
                masked(original, phase, 0).subrange(start, end));
        }
        if width == 64 {
            xor_wide(&mut bytes[i..i + 64], phase);
        } else {
            xor(&mut bytes[i..i + 16], phase);
        }
        i += width;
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
    proof! { assert(bytes@ =~= masked(old(bytes)@, phase, 0)); }
}

#[inline]
#[cfg_attr(verus_only, verus_spec(
    requires old(chunk).len() == 64,
    ensures final(chunk)@ == masked(old(chunk)@, key, 0),
))]
fn xor_wide(chunk: &mut [u8], key: [u8; 4]) {
    // Explicit 16-byte operations keep vector XOR in the wide loop.
    let (a, rest) = chunk.split_at_mut(16);
    let (b, rest) = rest.split_at_mut(16);
    let (c, d) = rest.split_at_mut(16);
    xor(a, key);
    xor(b, key);
    xor(c, key);
    xor(d, key);
    #[cfg(verus_only)]
    proof! {
        let input = old(chunk)@;
        cut(input, key, 16);
        cut(input.skip(16), key, 16);
        cut(input.skip(16).skip(16), key, 16);
        assert(chunk@ =~= masked(input, key, 0));
    }
}

// vstd lacks as_chunks, FlatMap and Vec::extend. Only the iterator is trusted.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(
    requires WIDTH == 16 || WIDTH == 64, bytes.len() % WIDTH == 0,
    ensures final(out)@ == old(out)@ + masked(bytes@, key, 0),
))]
fn append_blocks<const WIDTH: usize>(out: &mut Vec<u8>, key: [u8; 4], bytes: &[u8]) {
    let (chunks, _) = bytes.as_chunks::<WIDTH>();
    out.extend(chunks.iter().copied().flat_map(|mut chunk| {
        if WIDTH == 64 {
            xor_wide(&mut chunk, key);
        } else {
            xor(&mut chunk, key);
        }
        chunk
    }));
}

#[inline]
#[cfg_attr(verus_only, verus_verify(spinoff_prover))]
#[cfg_attr(verus_only, verus_spec(
    requires bytes.len() % 16 == 0,
    ensures final(out)@ == old(out)@ + masked(bytes@, key, 0),
))]
fn whole_blocks(out: &mut Vec<u8>, key: [u8; 4], bytes: &[u8]) {
    let wide = bytes.len() - bytes.len() % 64;
    if wide != 0 {
        append_blocks::<64>(out, key, &bytes[..wide]);
    }
    #[cfg(verus_only)]
    proof! {
        let all = masked(bytes@, key, 0);
        assert(masked(bytes@.take(wide as int), key, 0) =~= all.take(wide as int));
        assert(out@ =~= old(out)@ + all.take(wide as int));
    }
    if wide != bytes.len() {
        append_blocks::<16>(out, key, &bytes[wide..]);
        #[cfg(verus_only)]
        proof! { assert(masked(bytes@.skip(wide as int), key, 0) =~= masked(bytes@, key, 0).skip(wide as int)); }
    }
    #[cfg(verus_only)]
    proof! { assert(out@ =~= old(out)@ + masked(bytes@, key, 0)); }
}

#[inline]
#[cfg_attr(verus_only, verus_spec(r => ensures
    r == bytes@[0] as u32 | ((bytes@[1] as u32) << 8)
        | ((bytes@[2] as u32) << 16) | ((bytes@[3] as u32) << 24),
))]
fn pack(bytes: [u8; 4]) -> u32 {
    let [a, b, c, d] = bytes;
    a as u32 | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
}

#[inline]
#[cfg_attr(verus_only, verus_spec(r => ensures r@ == masked(bytes@, key, 0)))]
fn xor_word(bytes: [u8; 4], key: [u8; 4]) -> [u8; 4] {
    let a = pack(bytes);
    let b = pack(key);
    let z = a ^ b;
    let out = [z as u8, (z >> 8) as u8, (z >> 16) as u8, (z >> 24) as u8];
    #[cfg(verus_only)]
    proof! {
        let p = bytes@[0]; let q = bytes@[1]; let r = bytes@[2]; let s = bytes@[3];
        let u = key@[0]; let v = key@[1]; let w = key@[2]; let x = key@[3];
        assert((z as u8) == p ^ u && ((z >> 8) as u8) == q ^ v
            && ((z >> 16) as u8) == r ^ w && ((z >> 24) as u8) == s ^ x) by(bit_vector)
            requires z == a ^ b,
                a == p as u32 | ((q as u32) << 8) | ((r as u32) << 16) | ((s as u32) << 24),
                b == u as u32 | ((v as u32) << 8) | ((w as u32) << 16) | ((x as u32) << 24);
        assert(out@ =~= masked(bytes@, key, 0));
    }
    out
}

#[cfg_attr(verus_only, verus_verify(spinoff_prover))]
#[cfg_attr(verus_only, verus_spec(ensures final(out)@ == old(out)@ + masked(bytes@, key, 0)))]
pub(super) fn extend_masked(out: &mut Vec<u8>, key: [u8; 4], bytes: &[u8]) {
    let n = bytes.len() % 16;
    let start = bytes.len() - n;
    #[cfg(verus_only)]
    proof! {
        cut(bytes@, key, start as int);
        assert(start == 0 ==> old(out)@ =~= old(out)@ + masked(bytes@.take(start as int), key, 0));
    }
    if start != 0 {
        out.reserve(bytes.len());
        whole_blocks(out, key, &bytes[..start]);
    }
    #[cfg(verus_only)]
    proof! { assert(out@ == old(out)@ + masked(bytes@.take(start as int), key, 0)); }
    if n != 0 {
        // Stage the remainder so Vec checks capacity once, not once per byte.
        let rest = &bytes[start..];
        let mut tail = [0u8; 16];
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= n, i % 4 == 0, n < 16, rest.len() == n,
                forall|j: int| 0 <= j < i ==> #[trigger] tail@[j] == rest@[j] ^ key@[j % 4],
            decreases n - i,
        ))]
        while i + 4 <= n {
            let input = [rest[i], rest[i + 1], rest[i + 2], rest[i + 3]];
            let [a, b, c, d] = xor_word(input, key);
            tail[i] = a;
            tail[i + 1] = b;
            tail[i + 2] = c;
            tail[i + 3] = d;
            i += 4;
        }
        let remainder = n % 4;
        let start_tail = n - remainder;
        #[cfg(verus_only)]
        proof! { assert(i == start_tail); }
        let mut j = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant j <= remainder < 4, start_tail % 4 == 0,
                start_tail + remainder == n, n < 16, rest.len() == n,
                forall|k: int| 0 <= k < start_tail + j ==> #[trigger] tail@[k] == rest@[k] ^ key@[k % 4],
            decreases remainder - j,
        ))]
        while j < remainder {
            tail[start_tail + j] = rest[start_tail + j] ^ key[j];
            j += 1;
        }
        #[cfg(verus_only)]
        proof! { assert(tail@.take(n as int) =~= masked(rest@, key, 0)); }
        out.extend_from_slice(&tail[..n]);
    }
    #[cfg(verus_only)]
    proof! {
        assert(masked(bytes@.skip(start as int), key, 0).len() == n);
        assert(out@ =~= old(out)@ + masked(bytes@, key, 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        // The verified in-place path does not use the trusted chunk iterator.
        #[test]
        fn fragmented_append_matches_one_mask(
            key: [u8; 4], offset: usize, prefix: Vec<u8>,
            pieces in proptest::collection::vec(proptest::collection::vec(proptest::num::u8::ANY, 0..=145), 1..=8),
        ) {
            let mut expected = prefix.clone();
            expected.extend(pieces.iter().flatten());
            apply_mask(key, offset, &mut expected[prefix.len()..]);

            let mut out = prefix;
            let mut phase = turned(key, offset);
            for piece in pieces {
                extend_masked(&mut out, phase, &piece);
                phase = turned(phase, piece.len());
            }
            proptest::prop_assert_eq!(out, expected);
        }
    }

    #[test]
    fn wide_append_preserves_unaligned_prefix_and_tail_phase() {
        let key = [0, 0x80, 0xff, 37];
        let input: Vec<_> = (0..=255u8).cycle().take(3 + 4096 + 16 + 11).collect();
        let source = &input[3..];
        let mut out = Vec::with_capacity(3 + source.len());
        out.extend_from_slice(b"old");
        extend_masked(&mut out, turned(key, 3), source);
        assert_eq!(&out[..3], b"old");
        assert_eq!(out.len(), 3 + source.len());
        for (i, byte) in source.iter().enumerate() {
            assert_eq!(out[3 + i], *byte ^ key[(i + 3) % 4]);
        }
    }

    #[test]
    fn append_matches_in_place() {
        let key = [0, 0x80, 0xff, 37];
        let input: Vec<_> = (0..=255u8).cycle().take(300).collect();
        for len in 0..=300 {
            for offset in 0..4 {
                let mut expected = input[..len].to_vec();
                apply_mask(key, offset, &mut expected);
                for (prefix, capacity) in [(0, 0), (1, 1), (15, 16), (17, 512)] {
                    let mut out = Vec::with_capacity(capacity);
                    out.resize(prefix, 0xa5);
                    extend_masked(&mut out, turned(key, offset), &input[..len]);
                    assert_eq!(&out[..prefix], &[0xa5; 17][..prefix]);
                    assert_eq!(&out[prefix..], expected);
                }
            }
        }
    }
}
