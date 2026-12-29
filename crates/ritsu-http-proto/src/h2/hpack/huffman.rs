use super::{tables::LENGTHS, Error};

// RFC 7541 Appendix B is canonical: within each length, codes are in
// symbol order. The full binary tree has 256 branches and 257 leaves.
const LEAF: u16 = 256;
static TREE: [[u16; 2]; 256] = tree();

const fn tree() -> [[u16; 2]; 256] {
    let mut branches = [[0; 2]; 256];
    let mut next = 1;
    let mut code = 0u32;
    let mut width = 1;
    while width <= 30 {
        code *= 2;
        let mut symbol = 0;
        while symbol < LENGTHS.len() {
            if LENGTHS[symbol] == width {
                let mut node = 0;
                let mut bit = width;
                while bit != 0 {
                    bit -= 1;
                    let side = ((code >> bit) & 1) as usize;
                    let edge = &mut branches[node][side];
                    if bit == 0 {
                        assert!(*edge == 0);
                        *edge = LEAF + symbol as u16;
                    } else if *edge == 0 {
                        *edge = next;
                        next += 1;
                    }
                    node = *edge as usize;
                }
                code += 1;
            }
            symbol += 1;
        }
        width += 1;
    }
    assert!(next == LEAF && code == 1 << 30);
    branches
}

// Output is a window into a single field's remaining allowance. Its size
// does not depend on the length prefix supplied by the peer.
pub(crate) fn decode(input: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    let mut node = 0;
    let mut pending = 0;
    let mut ones = true;
    let mut written = 0;
    for byte in input {
        for bit in (0..8).rev() {
            let side = (byte >> bit) & 1;
            pending += 1;
            ones &= side == 1;
            node = TREE[node as usize][side as usize];
            if node >= LEAF {
                let octet = u8::try_from(node - LEAF).map_err(|_| Error::Compression)?;
                *output.get_mut(written).ok_or(Error::Limit)? = octet;
                written += 1;
                node = 0;
                pending = 0;
                ones = true;
            }
        }
    }
    // Padding must be a prefix of EOS; a whole EOS was rejected above.
    if pending > 7 || !ones {
        return Err(Error::Compression);
    }
    Ok(written)
}
