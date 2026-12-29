#![cfg(feature = "unstable-h3")]
use ritsu_http_proto::h3::varint::{decode, encode, MAX};

#[test]
fn width_boundaries_and_rfc_9000_vectors() {
    for (n, width) in [
        (0, 1),
        (63, 1),
        (64, 2),
        (16383, 2),
        (16384, 4),
        (1073741823, 4),
        (1073741824, 8),
        (MAX, 8),
    ] {
        let mut bytes = vec![42];
        assert!(encode(&mut bytes, n));
        assert_eq!(bytes.len(), 1 + width);
        for cut in 0..width {
            assert_eq!(decode(&bytes[1..1 + cut]), None);
        }
        bytes.push(99);
        assert_eq!(decode(&bytes[1..]), Some((n, &[99][..])));
    }
    for (wire, n) in [
        (&[0x40, 0x25][..], 37),
        (&[0x7b, 0xbd], 15293),
        (&[0x9d, 0x7f, 0x3e, 0x7d], 494878333),
        (
            &[0xc2, 0x19, 0x7c, 0x5e, 0xff, 0x14, 0xe8, 0x8c],
            151288809941952652,
        ),
    ] {
        assert_eq!(decode(wire), Some((n, &[][..])));
    }
    let mut out = vec![7];
    assert!(!encode(&mut out, MAX + 1));
    assert_eq!(out, [7]);
}
