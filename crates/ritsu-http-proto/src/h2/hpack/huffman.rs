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
pub(super) fn decode(input: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    super::bits::decode(&TREE, input, output)
}

#[test]
fn appendix_b_paths_are_prefix_free() {
    // The leading sentinel preserves zero bits. No proper prefix may be a leaf.
    for (symbol, &code) in super::codes::CODES.iter().enumerate() {
        let mut node = 0;
        for bit in (0..31 - code.leading_zeros()).rev() {
            assert!(node < LEAF);
            node = TREE[node as usize][((code >> bit) & 1) as usize];
        }
        assert_eq!(node, LEAF + symbol as u16);
    }
    assert_eq!(super::codes::CODES[256], 0x7fff_ffff);
}
