//! HPACK bit reader shared with proofs/hpack.rs.
#[cfg(verus_only)]
use vstd::prelude::*;

/// A decode failure is terminal for the connection, even on a refused stream.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Malformed representation or illegal table operation (COMPRESSION_ERROR).
    Compression,
    /// The field block exceeds local policy (ENHANCE_YOUR_CALM).
    Limit,
}

pub(super) type Tree = [[u16; 2]; 256];

#[cfg(verus_only)]
verus! {
    // Follow one high bit at a time. A leaf restarts the path; only a
    // short all-one path may remain after the last complete symbol.
    pub open spec fn scan(tree: Tree, s: Seq<u8>, i: nat, bits: nat, node: u16,
        pending: nat, ones: bool, out: Seq<u8>, room: nat) -> Result<Seq<u8>, Error>
        decreases s.len() - i, bits,
    {
        if i >= s.len() {
            if pending <= 7 && ones { Ok(out) } else { Err(Error::Compression) }
        } else if bits == 0 {
            scan(tree, s, i + 1, 8, node, pending, ones, out, room)
        } else {
            let k = (bits - 1) as nat;
            let side = (s[i as int] >> (k as u32)) & 1u8;
            let next = tree[node as int][side as int];
            if next < 256 {
                scan(tree, s, i, k, next, pending + 1, ones && side == 1, out, room)
            } else if next >= 512 {
                Err(Error::Compression)
            } else if out.len() >= room {
                Err(Error::Limit)
            } else {
                scan(tree, s, i, k, 0, 0, true, out.push((next - 256) as u8), room)
            }
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires input.len() <= 65536,
    ensures final(output).len() == old(output).len(),
        r.is_ok() ==> r.unwrap() <= final(output).len(),
        scan(*tree, input@, 0, 8, 0, 0, true, Seq::empty(), old(output)@.len()) == match r {
            Ok(n) => Ok(final(output)@.take(n as int)), Err(e) => Err(e),
        },
))]
pub(super) fn decode(tree: &Tree, input: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    let mut node = 0u16;
    let mut pending = 0;
    let mut ones = true;
    let mut written = 0;
    let mut i = 0;
    #[cfg(verus_only)]
    proof! { assert(output@.take(0) =~= Seq::<u8>::empty()); }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            i <= input.len() <= 65536, node < 256, 0 <= pending <= 8 * i,
            written <= output.len() == old(output).len(),
            scan(*tree, input@, 0, 8, 0, 0, true, Seq::empty(), output@.len()) ==
                scan(*tree, input@, i as nat, 8, node, pending as nat, ones,
                    output@.take(written as int), output@.len()),
        decreases input.len() - i,
    ))]
    while i < input.len() {
        let byte = input[i];
        let mut bit = 8u32;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                i < input.len() <= 65536, byte == input@[i as int], bit <= 8,
                node < 256, 0 <= pending <= 8 * i + 8 - bit,
                written <= output.len() == old(output).len(),
                scan(*tree, input@, 0, 8, 0, 0, true, Seq::empty(), output@.len()) ==
                    scan(*tree, input@, i as nat, bit as nat, node, pending as nat, ones,
                        output@.take(written as int), output@.len()),
            decreases bit,
        ))]
        while bit > 0 {
            bit -= 1;
            let side = (byte >> bit) & 1;
            #[cfg(verus_only)]
            proof! { assert(((byte >> bit) & 1u8) < 2u8) by (bit_vector); }
            pending += 1;
            ones &= side == 1;
            node = tree[node as usize][side as usize];
            if node >= 256 {
                if node >= 512 {
                    return Err(Error::Compression);
                }
                if written >= output.len() {
                    return Err(Error::Limit);
                }
                let octet = (node - 256) as u8;
                #[cfg(verus_only)]
                proof! {
                    assert(output@.update(written as int, octet).take(written + 1)
                        =~= output@.take(written as int).push(octet));
                }
                output[written] = octet;
                written += 1;
                node = 0;
                pending = 0;
                ones = true;
            }
        }
        i += 1;
    }
    if pending > 7 || !ones {
        return Err(Error::Compression);
    }
    Ok(written)
}
