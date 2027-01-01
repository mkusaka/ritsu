#![cfg(feature = "unstable-h3")]
use ritsu_http_proto::h3::streams::{Peer, Request, Stage, Uni};
use ritsu_http_proto::h3::varint::{decode, encode, MAX};
use ritsu_http_proto::h3::{frame, settings, Error};

#[test]
fn unidirectional_types_survive_splits_and_cannot_reopen() {
    for (ty, role) in [(0, Uni::Control), (2, Uni::Encoder), (3, Uni::Decoder)] {
        let mut peer = Peer::start();
        assert_eq!(peer.open(&[64]), Ok(None));
        assert_eq!(peer.open(&[64, ty, 42]), Ok(Some((role, &[42][..]))));
        assert_eq!(peer.open(&[ty]), Err(Error::StreamCreation));
        assert_eq!(peer.open(&[33]), Err(Error::StreamCreation));
        let mut peer = Peer::start();
        peer.open(&[ty]).unwrap();
        assert_eq!(peer.close(role), Err(Error::ClosedCritical));
        assert_eq!(peer.open(&[ty]), Err(Error::ClosedCritical));
    }
    let mut peer = Peer::start();
    for _ in 0..2 {
        assert_eq!(peer.open(&[33]), Ok(Some((Uni::Ignore, &[][..]))));
        assert_eq!(peer.close(Uni::Ignore), Ok(()));
    }
    for ty in [3, 0, 2] {
        assert!(peer.open(&[ty]).is_ok());
    }
    assert_eq!(peer.open(&[1]), Err(Error::StreamCreation));
}

fn control() -> Peer {
    let mut peer = Peer::start();
    assert_eq!(peer.open(&[0]), Ok(Some((Uni::Control, &[][..]))));
    peer
}

#[test]
fn control_first_once_drain_and_push_rules() {
    for t in [0, 1, 33] {
        assert_eq!(
            control().control(&[t, 0]).err(),
            Some(Error::MissingSettings)
        );
    }
    for (bad, err) in [
        (&[4, 0][..], Error::Unexpected),
        (&[1, 0], Error::Unexpected),
        (&[0, 0], Error::Unexpected),
        (&[5, 0], Error::Unexpected),
        (&[3, 1, 0], Error::Id),
        (&[7, 1, 4], Error::Id),
        (&[13, 1, 2], Error::Id),
        (&[7, 1, 64], Error::Frame),
    ] {
        let mut peer = control();
        assert!(matches!(peer.control(&[4]), Ok(None)));
        let mut input = &[
            4, 0, 33, 0, 7, 1, 5, 7, 1, 3, 7, 1, 3, 13, 1, 0, 13, 1, 3, 13, 1, 3,
        ][..];
        while !input.is_empty() {
            input = peer.control(input).unwrap().unwrap().1;
        }
        assert_eq!(peer.control(bad).err(), Some(err));
        assert_eq!(peer.control(&[33, 0]).err(), Some(err));
    }
}

#[test]
fn request_order_total_and_only_one_delivery() {
    let mut req = Request::start();
    let mut input = &[
        33, 0, 1, 2, 0, 0, 0, 1, 9, 0, 0, 33, 0, 0, 2, 4, 5, 1, 2, 0, 0, 33, 0,
    ][..];
    while !input.is_empty() {
        let len = (req.stage() == Stage::Initial).then_some(3);
        input = req.receive(input, len).unwrap().unwrap().1;
    }
    assert_eq!(req.stage(), Stage::Trailers);
    assert_eq!(req.finish(input), Ok(true));
    assert_eq!(req.finish(input), Ok(false));
    assert_eq!(req.receive(&[1, 0], None).err(), Some(Error::Unexpected));
    assert_eq!(req.finish(input), Err(Error::Unexpected));
    let mut req = Request::start();
    req.receive(&[1, 0], None).unwrap();
    assert_eq!(req.finish(&[]), Ok(true));
    // Extensions are ignored before FIN, not after delivery.
    assert_eq!(req.receive(&[33, 0], None).err(), Some(Error::Unexpected));
    for bad in [&[0, 0][..], &[4, 0], &[7, 1, 0], &[3, 1, 0], &[13, 1, 0]] {
        assert_eq!(
            Request::start().receive(bad, None).err(),
            Some(Error::Unexpected)
        );
    }
    for bad in [[0, 0], [1, 0]] {
        let mut req = Request::start();
        for _ in 0..2 {
            req.receive(&[1, 0], None).unwrap();
        }
        assert_eq!(req.receive(&bad, None).err(), Some(Error::Unexpected));
    }
}

#[test]
fn length_mismatch_fin_and_error_scope() {
    assert_eq!(Request::start().finish(&[]), Err(Error::Incomplete));
    assert_eq!(Request::start().finish(&[1]), Err(Error::Frame));
    for expected in [0, 1, u64::MAX] {
        let mut req = Request::start();
        req.receive(&[1, 0], Some(expected)).unwrap();
        if expected == 0 {
            assert_eq!(req.receive(&[0, 1, 8], None).err(), Some(Error::Message));
        } else if expected == 1 {
            assert_eq!(req.receive(&[1, 0], None).err(), Some(Error::Message));
        }
        assert_eq!(req.finish(&[]), Err(Error::Message));
    }
    let mut req = Request::start();
    req.receive(&[1, 0], Some(1)).unwrap();
    req.receive(&[0, 1, 8], None).unwrap();
    req.receive(&[0, 0], None).unwrap();
    assert_eq!(req.receive(&[0, 1, 8], None).err(), Some(Error::Message));
    let mut req = Request::start();
    req.receive(&[1, 0], None).unwrap();
    assert_eq!(req.receive(&[1, 0], Some(0)).err(), Some(Error::Message));
    let mut req = Request::start();
    req.receive(&[1, 0], None).unwrap();
    let max = frame::encode(0, &vec![0; 1_048_576]).unwrap();
    req.receive(&max, None).unwrap();
    assert_eq!(
        req.receive(&[0, 1, 0], None).err(),
        Some(Error::ExcessiveLoad)
    );
    for (error, code) in [
        (Error::StreamCreation, 0x103),
        (Error::ClosedCritical, 0x104),
        (Error::Unexpected, 0x105),
        (Error::Frame, 0x106),
        (Error::ExcessiveLoad, 0x107),
        (Error::Id, 0x108),
        (Error::Settings, 0x109),
        (Error::MissingSettings, 0x10a),
        (Error::Incomplete, 0x10d),
        (Error::Message, 0x10e),
    ] {
        assert_eq!(error as u64, code);
        assert_eq!(error.connection(), code <= 0x10a);
    }
}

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
        assert_eq!(frame::decode(&[t, 9]).err(), Some(Error::Frame));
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
    assert_eq!(settings::parse(&[0, 0]), Ok(None));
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
