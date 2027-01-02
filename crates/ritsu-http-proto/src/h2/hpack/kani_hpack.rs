//! Sequential wire checks: no connection, dynamic table or allocations beyond the encoded integer.
use super::{bits, bounds::integer, codes::CODES, encode::prefix, huffman::TREE};
use alloc::vec::Vec;

#[kani::proof]
#[kani::unwind(32)]
fn hpack_integer() {
    // Supported prefix widths; arbitrary lengths through the decoder's ten-byte limit.
    let input: [u8; 10] = kani::any();
    let len = kani::any_where(|n: &usize| *n <= input.len());
    let width = kani::any_where(|n: &u8| (1..=8).contains(n));
    let mask = (255u16 >> (8 - width)) as u8;
    if let Some((value, used)) = integer(&input[..len], mask) {
        assert!(used > 0 && used <= len, "HPACK integer consumption");
        let cut = kani::any_where(|n: &usize| *n <= len);
        assert_eq!(
            integer(&input[..cut], mask),
            (cut >= used).then_some((value, used)),
            "HPACK integer retained prefix"
        );
    }
    let n = kani::any::<usize>() >> 1;
    let mut wire = Vec::with_capacity(10);
    prefix(&mut wire, !mask, mask, n);
    assert_eq!(
        integer(&wire, mask),
        Some((n, wire.len())),
        "HPACK integer round trip"
    );
}

#[kani::proof]
#[kani::unwind(9)]
fn hpack_huffman() {
    // One arbitrary Appendix B symbol (including the forbidden EOS), or two
    // arbitrary encoded octets. The test table is independent of the runtime tree.
    let symbol = kani::any_where(|i: &usize| *i < CODES.len());
    let code = CODES[symbol];
    let width = 31 - code.leading_zeros();
    let pad = (8 - width % 8) % 8;
    let bytes = ((code << pad) | ((1 << pad) - 1)).to_be_bytes();
    let mut output = [0; 4];
    let result = bits::decode(
        &TREE,
        &bytes[4 - ((width + pad) / 8) as usize..],
        &mut output,
    );
    if symbol == 256 {
        assert_eq!(result, Err(bits::Error::Compression), "HPACK rejects EOS");
    } else {
        assert!(
            result == Ok(1) && output[0] == symbol as u8,
            "HPACK Huffman symbol"
        );
    }
    let raw: [u8; 2] = kani::any();
    let room = kani::any_where(|n: &usize| *n <= output.len());
    if let Ok(n) = bits::decode(&TREE, &raw, &mut output[..room]) {
        assert!(n <= room);
    }
}
