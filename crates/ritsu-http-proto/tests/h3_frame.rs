#![cfg(feature = "unstable-h3")]
use ritsu_http_proto::h3::varint::{decode, encode, MAX};
use ritsu_http_proto::h3::{frame, settings, Error};

#[test]
fn frame_wire_boundaries() {
    for (kind, body, parameter) in [
        (0, &[0, 1, 2, 3][..], None),
        (1, &[0, 0], None),
        (3, &[0x40, 0], Some(0)),
        (4, &[6, 42, 1, 3], Some(42)),
        (7, &[63], Some(63)),
        (13, &[255; 8], Some(MAX)),
        (0x21, &[], None),
        (MAX, &[9], None),
    ] {
        let mut wire = frame::encode(kind, body).unwrap();
        for cut in 0..wire.len() {
            assert!(matches!(frame::decode(&wire[..cut]), Ok(None)));
        }
        wire.extend_from_slice(&[4, 0]);
        let (f, tail) = frame::decode(&wire).unwrap().unwrap();
        assert_eq!(
            (f.kind, f.payload, f.parameter, tail),
            (kind, body, parameter, &[4, 0][..])
        );
    }
    let (f, tail) = frame::decode(&[64, 0, 64, 1, 9, 7]).unwrap().unwrap();
    assert_eq!((f.kind, f.payload, tail), (0, &[9][..], &[7][..]));
    for t in [2, 5, 6, 8, 9] {
        assert_eq!(frame::decode(&[t, 0]).err(), Some(Error::Unexpected));
        assert_eq!(frame::encode(t as u64, &[]), Err(Error::Unexpected));
    }
    for t in [3, 7, 13] {
        for b in [&[][..], &[64], &[0, 0], &[255; 9]] {
            let wire = [&[t, b.len() as u8][..], b].concat();
            assert_eq!(frame::decode(&wire).err(), Some(Error::Frame));
            assert_eq!(frame::encode(t as u64, b), Err(Error::Frame));
        }
    }
    for (t, max) in [(4, 1024), (1, 65536), (0, 1048576), (99, 1048576)] {
        let mut wire = vec![];
        assert!(encode(&mut wire, t) && encode(&mut wire, max + 1));
        assert_eq!(frame::decode(&wire).err(), Some(Error::ExcessiveLoad));
        wire.clear();
        assert!(encode(&mut wire, t) && encode(&mut wire, max));
        assert!(matches!(frame::decode(&wire), Ok(None)));
    }
    assert_eq!(frame::encode(MAX + 1, &[]), Err(Error::Frame));
}

#[test]
fn settings_count_unknowns_and_compare_decoded_ids() {
    assert_eq!(settings::parse(&[]), Ok(None));
    for id in 2..=5 {
        assert_eq!(settings::parse(&[id, 0]), Err(Error::Settings));
    }
    for id in [1, 6, 7, 0x21] {
        assert_eq!(settings::parse(&[id, 1, 64, id, 2]), Err(Error::Settings));
    }
    for b in [&[64][..], &[6], &[6, 64]] {
        assert_eq!(settings::parse(b), Err(Error::Frame));
    }
    let mut bytes = vec![];
    for id in 100..164 {
        assert!(encode(&mut bytes, id) && encode(&mut bytes, MAX));
    }
    assert_eq!(settings::parse(&bytes), Ok(None));
    bytes.extend_from_slice(&[1, 0]);
    assert_eq!(settings::parse(&bytes), Err(Error::ExcessiveLoad));
}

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
