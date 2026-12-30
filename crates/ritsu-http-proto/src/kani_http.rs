//! Bounded, sequential checks on the production codecs; no transport or allocation failures.
use crate::h3::{frame, varint};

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
    // One two-octet extension type with either of two small lengths; the
    // varint and frame limit checks cover the other wire widths and lengths.
    let kind = 64;
    let body: [u8; 2] = kani::any();
    let size = 1 + usize::from(kani::any::<bool>());
    let mut wire = frame::encode(kind, &body[..size]).unwrap();
    let end = wire.len();
    wire.push(b'!');
    let cut = kani::any_where(|n: &usize| *n < end);
    // The stateless API keeps the prefix rather than parsing the suffix alone.
    assert!(frame::decode(&wire[..cut]) == Ok(None));
    let (head, rest) = frame::decode(&wire).unwrap().unwrap();
    assert!(
        head.kind == kind && head.payload == &body[..size] && rest == b"!",
        "HTTP/3 frame round trip"
    );
}
