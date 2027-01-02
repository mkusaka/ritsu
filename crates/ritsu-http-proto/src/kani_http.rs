//! Bounded, sequential checks on the production codecs; no transport or allocation failures.
use crate::h3::{frame, varint};
use alloc::vec::Vec;

#[kani::proof]
#[kani::unwind(20)]
fn quic_varint() {
    // Any u64 (including unencodable values), any wire width and any cut.
    let value: u64 = kani::any();
    let mut wire = Vec::with_capacity(8);
    assert_eq!(varint::encode(&mut wire, value), value <= varint::MAX);
    if value <= varint::MAX {
        assert_eq!(
            varint::decode(&wire),
            Some((value, &[][..])),
            "QUIC integer round trip"
        );
    } else {
        assert!(wire.is_empty());
    }
    let bytes: [u8; 8] = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= bytes.len());
    let (decoded, rest) = varint::decode(&bytes).unwrap();
    let size = 1 << (bytes[0] >> 6);
    assert_eq!(rest, &bytes[size..], "QUIC integer wire width");
    assert_eq!(
        varint::decode(&bytes[..cut]),
        (cut >= size).then(|| (decoded, &bytes[size..cut]))
    );
}

#[kani::proof]
#[kani::unwind(10)]
fn h3_header() {
    // One two-octet extension type, a symbolic data octet and an unread
    // suffix. The varint and frame-limit cuts cover all length widths.
    let body: [u8; 1] = kani::any();
    let raw = [0x40, 0x40, 1, body[0], b'!'];
    let wire = frame::encode(64, &body).unwrap();
    assert_eq!(wire.as_slice(), &raw[..4], "HTTP/3 frame round trip");

    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let decoded = frame::decode(&raw[..cut]).unwrap();
    if cut < 4 {
        assert!(decoded.is_none());
    } else {
        let (head, rest) = decoded.unwrap();
        assert!(head.kind == 64 && head.payload == &body && rest == &raw[4..cut]);
    }
}
