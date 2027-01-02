use super::frame::{Codec, Error, Frame, Payload, SendError, PREFACE};
use alloc::{vec, vec::Vec};

fn wire(ty: u8, flags: u8, id: u32, bytes: &[u8]) -> Vec<u8> {
    let mut v = vec![
        (bytes.len() >> 16) as u8,
        (bytes.len() >> 8) as u8,
        bytes.len() as u8,
        ty,
        flags,
    ];
    v.extend(id.to_be_bytes());
    v.extend(bytes);
    v
}

fn one<'a>(c: &'a mut Codec, bytes: &[u8]) -> Frame<'a> {
    let (n, r) = c.receive(bytes);
    assert_eq!(n, bytes.len());
    r.unwrap().unwrap()
}

fn start() -> Codec {
    let mut c = Codec::new();
    assert!(c.advance(c.pending().len()));
    assert_eq!(c.receive(PREFACE), (24, Ok(None)));
    c
}

fn ready() -> Codec {
    let mut c = start();
    assert!(matches!(
        one(&mut c, &wire(4, 0, 0, &[])).payload,
        Payload::Settings(_)
    ));
    c
}

#[test]
fn rfc_9113_section_3_4_and_first_frame() {
    let magic = [
        0x50, 0x52, 0x49, 0x20, 0x2a, 0x20, 0x48, 0x54, 0x54, 0x50, 0x2f, 0x32, 0x2e, 0x30, 0x0d,
        0x0a, 0x0d, 0x0a, 0x53, 0x4d, 0x0d, 0x0a, 0x0d, 0x0a,
    ];
    assert_eq!(&magic, PREFACE);
    for i in 0..24 {
        let mut bad = magic;
        bad[i] ^= 1;
        assert_eq!(
            super::frame_bytes::magic(&bad, PREFACE),
            (i + 1, false, &bad[i + 1..])
        );
        let mut c = Codec::new();
        assert_eq!(c.receive(&bad), (i + 1, Err(Error::Preface)));
        assert_eq!(c.receive(PREFACE), (0, Err(Error::Preface)));
    }
    for packet in [
        wire(4, 1, 0, &[]),
        wire(6, 0, 0, b"12345678"),
        wire(255, 0, 0, &[]),
    ] {
        assert_eq!(start().receive(&packet), (9, Err(Error::Protocol)));
    }
    let hello = [
        &magic[..],
        &wire(4, 0, 0, &[]),
        &wire(1, 4, 1, &[0x82, 0x86, 0x84]),
    ]
    .concat();
    for end in 0..=hello.len() {
        let mut c = Codec::new();
        let mut at = 0;
        while at < end {
            let (count, result) = c.receive(&hello[at..end]);
            assert!(count > 0 && result.is_ok());
            at += count;
        }
        assert_eq!(
            c.finish(),
            if end == 33 || end == hello.len() {
                Ok(())
            } else {
                Err(Error::Truncated)
            }
        );
    }
}

#[test]
fn payloads_and_block_lock() {
    let mut c = ready();
    let f = one(&mut c, &wire(0, 0xff, 0x8000_0001, b"\x02abc\0\0"));
    assert_eq!((f.stream, f.len, f.payload), (1, 6, Payload::Data(b"abc")));
    // RFC 7541 C.3.1 first request split across padded HEADERS and CONTINUATION.
    let head = [1, 0, 0, 0, 0, 15, 0x82, 0x86, 0x84, 0x41, 15, 0];
    assert_eq!(
        one(&mut c, &wire(1, 40, 1, &head)).payload,
        Payload::Headers(&head[6..11])
    );
    assert_eq!(
        one(&mut c, &wire(9, 12, 1, b"www.example.com")).payload,
        Payload::Continuation(b"www.example.com")
    );
    assert_eq!(
        one(&mut c, &wire(2, 0, 1, &[0; 5])).payload,
        Payload::Priority
    );
    assert_eq!(
        one(&mut c, &wire(3, 0, 1, &[0, 0, 0, 8])).payload,
        Payload::Reset(8)
    );
    assert_eq!(
        one(&mut c, &wire(6, 1, 0, b"12345678")).payload,
        Payload::Ping(*b"12345678")
    );
    assert_eq!(
        one(&mut c, &wire(7, 0, 0, &[128, 0, 0, 3, 0, 0, 0, 1, 7])).payload,
        Payload::GoAway(3, 1, &[7])
    );
    assert_eq!(
        one(&mut c, &wire(8, 0, 0, &[128, 0, 0, 1])).payload,
        Payload::WindowUpdate(1)
    );
    assert_eq!(
        one(&mut c, &wire(16, 0, 0, b"\0\0\0\x03u=1")).payload,
        Payload::PriorityUpdate(3, b"u=1")
    );
    assert_eq!(c.finish(), Ok(()));
    for packet in [
        wire(9, 4, 3, &[]),
        wire(128, 0, 1, &[]),
        wire(6, 0, 0, &[0; 8]),
    ] {
        let mut c = ready();
        one(&mut c, &wire(1, 0, 1, &[]));
        assert_eq!(c.receive(&packet), (9, Err(Error::Protocol)));
    }
    let mut c = ready();
    one(&mut c, &wire(1, 0, 1, &[]));
    assert_eq!(c.finish(), Err(Error::Truncated));
}

#[test]
fn error_scope_and_checked_sizes() {
    for (ty, flags, id, len) in [
        (0, 8, 1, 0),
        (1, 40, 1, 5),
        (3, 0, 1, 5),
        (4, 1, 0, 6),
        (4, 0, 0, 5),
        (5, 8, 1, 4),
        (6, 0, 0, 9),
        (7, 0, 0, 7),
        (8, 0, 1, 3),
        (16, 0, 0, 3),
        (255, 0, 0, 16385),
    ] {
        let packet = wire(ty, flags, id, &vec![0; len]);
        let mut c = ready();
        assert_eq!(c.receive(&packet[..9]), (9, Err(Error::FrameSize)));
        assert_eq!(c.receive(&packet), (0, Err(Error::FrameSize)));
    }
    for ty in [0, 1, 2, 3, 5, 9] {
        assert_eq!(
            ready().receive(&wire(ty, 0, 0, &[])).1,
            Err(Error::Protocol)
        );
    }
    for ty in [4, 6, 7, 16] {
        assert_eq!(
            ready().receive(&wire(ty, 0, 1, &[])).1,
            Err(Error::Protocol)
        );
    }
    for packet in [
        wire(0, 8, 1, &[1]),
        wire(1, 40, 1, &[1; 6]),
        wire(5, 4, 1, &[0; 4]),
        wire(8, 0, 0, &[128, 0, 0, 0]),
        wire(16, 0, 0, &[0; 4]),
        wire(16, 0, 0, &[0, 0, 0, 2]),
    ] {
        assert_eq!(ready().receive(&packet).1, Err(Error::Protocol));
    }
    let mut c = ready();
    for (packet, err) in [
        (wire(2, 0, 1, &[0; 6]), Error::FrameSize),
        (wire(8, 0, 1, &[0; 4]), Error::Protocol),
    ] {
        assert_eq!(one(&mut c, &packet).payload, Payload::StreamError(err));
    }
    assert_eq!(
        one(&mut c, &wire(0, 8, 1, &[0])).payload,
        Payload::Data(&[])
    );
}

fn settings(pairs: &[(u16, u32)]) -> Vec<u8> {
    let mut data = Vec::new();
    for (id, val) in pairs {
        data.extend(id.to_be_bytes());
        data.extend(val.to_be_bytes());
    }
    wire(4, 0, 0, &data)
}

#[test]
fn no_push_headers_before_payload_storage() {
    let mut c = ready();
    let packet = wire(1, 4, 2, &[0; 16384]);
    assert_eq!(c.receive(&packet[..9]), (9, Err(Error::Protocol)));
    assert_eq!(ready().send(1, 4, 2, &[]), Err(SendError::Invalid));
}

#[test]
fn priority_setting_cannot_change_even_within_preface() {
    for value in [0, 1] {
        let mut c = start();
        one(&mut c, &settings(&[(9, value); 2]));
        assert_eq!(
            start().receive(&settings(&[(9, value), (9, 1 - value)])).1,
            Err(Error::Protocol)
        );
    }
}

#[test]
fn ordered_settings_and_receipts() {
    let mut c = start();
    let pairs = [
        (4, 0),
        (4, 0x7fff_ffff),
        (99, 123),
        (0x0102, 123), // Unknown, not ENABLE_PUSH.
        (9, 1),
        (5, 0xff_ffff),
        (2, 0),
        (3, 5),
        (6, 42),
        (1, 10),
    ];
    let Payload::Settings(changes) = one(&mut c, &settings(&pairs)).payload else {
        panic!()
    };
    assert_eq!(changes.before.initial_window_size, 65535);
    assert_eq!(changes.entries().collect::<Vec<_>>(), pairs);
    let p = c.peer();
    assert_eq!(
        (p.initial_window_size, p.max_frame_size, p.header_table_size),
        (0x7fff_ffff, 0xff_ffff, 10)
    );
    assert_eq!(
        (p.max_concurrent_streams, p.max_header_list_size),
        (Some(5), Some(42))
    );
    assert!(!p.enable_push && p.no_rfc7540_priorities);
    one(&mut c, &settings(&[(9, 1); 32]));
    for _ in 0..2 {
        c.send(4, 1, 0, &[]).unwrap();
        assert_eq!(c.pending(), wire(4, 1, 0, &[]));
        assert!(c.advance(9));
    }
    assert_eq!(c.send(4, 1, 0, &[]), Err(SendError::Invalid));
    assert_eq!(c.receive(&settings(&[(9, 0)])).1, Err(Error::Protocol));
    for pair in [(2, 2), (9, 2), (5, 16383), (5, 0x100_0000)] {
        assert_eq!(
            start().receive(&settings(&[pair, (pair.0, 1)])).1,
            Err(Error::Protocol)
        );
    }
    assert_eq!(
        ready().receive(&settings(&[(4, 0x8000_0000), (4, 0)])).1,
        Err(Error::FlowControl)
    );
    assert_eq!(
        ready().receive(&settings(&[(99, 0); 33])),
        (9, Err(Error::EnhanceYourCalm))
    );
    let mut c = ready();
    let ack = wire(4, 1, 0, &[]);
    assert!(c.awaiting_ack());
    assert_eq!(one(&mut c, &ack).payload, Payload::SettingsAck);
    assert!(!c.awaiting_ack());
    assert_eq!(c.receive(&ack).1, Err(Error::Protocol));
}

#[test]
fn frame_length_includes_the_high_octet() {
    for limit in [65_535, 65_536] {
        let mut c = ready();
        one(&mut c, &wire(4, 1, 0, &[]));
        c.advertise(limit).unwrap();
        assert!(c.advance(c.pending().len()));
        let header = [1, 0, 0, 0, 0, 0, 0, 0, 1];
        let expected = if limit == 65_536 {
            Ok(None)
        } else {
            Err(Error::FrameSize)
        };
        assert_eq!(c.receive(&header), (9, expected));
    }
}

#[test]
fn old_limit_survives_until_ack() {
    let mut c = ready();
    let ack = wire(4, 1, 0, &[]);
    one(&mut c, &ack);
    let large = vec![0; 16385];
    for limit in [16385, 16384] {
        c.advertise(limit).unwrap();
        assert_eq!(c.pending(), settings(&[(5, limit as u32)]));
        assert!(c.advance(15));
        assert_eq!(c.advertise(limit), Err(SendError::Busy));
        assert_eq!(one(&mut c, &wire(0, 0, 1, &large)).len, 16385);
        one(&mut c, &ack);
    }
    assert_eq!(
        c.receive(&wire(0, 0, 1, &large)),
        (9, Err(Error::FrameSize))
    );
    assert_eq!(ready().send(0, 0, 1, &large), Err(SendError::Invalid));
}

#[test]
fn output_priority_requires_five_bytes() {
    let mut c = ready();
    for len in [4, 6] {
        assert_eq!(c.send(2, 0, 1, &[0; 6][..len]), Err(SendError::Invalid));
    }
    c.send(2, 0, 1, &[0; 5]).unwrap();
    assert_eq!(c.pending(), wire(2, 0, 1, &[0; 5]));
}

#[test]
fn output_headers_accept_priority() {
    let mut c = ready();
    c.send(1, 0x24, 1, &[0; 5]).unwrap();
    assert_eq!(c.pending(), wire(1, 0x24, 1, &[0; 5]));
}

#[test]
fn output_requires_zero_reserved_bits_and_padding() {
    let mut c = ready();
    for (ty, flags, stream, data) in [
        (0, 8, 1, &[1, 1][..]),
        (1, 12, 1, &[2, 0, 1]),
        (0, 2, 1, &[]),
        (9, 1, 1, &[]),
        (6, 2, 0, &[0; 8]),
        (7, 0, 0, &[128; 8]),
        (8, 0, 1, &[128, 0, 0, 1]),
    ] {
        assert_eq!(c.send(ty, flags, stream, data), Err(SendError::Invalid));
        assert!(c.pending().is_empty());
    }
    c.send(0, 9, 1, &[1, 1, 0]).unwrap();
    assert_eq!(c.pending(), wire(0, 9, 1, &[1, 1, 0]));
}

#[test]
fn direct_data_obeys_the_same_frame_boundaries() {
    let data = wire(0, 1, 1, &[7; 16384]);
    assert_eq!(start().data_header(&data), None);
    let mut c = ready();
    assert_eq!(c.data_header(&data[..8]), None);
    assert_eq!(c.data_header(&data[..9]), Some((1, 1, 16384)));
    assert_eq!(c.data_header(&wire(0, 8, 1, &[0])), None);
    assert_eq!(c.data_header(&wire(0, 1, 0, &[])), None);
    assert_eq!(c.data_header(&wire(0, 1, 1, &[0; 16385])), None);
    one(&mut c, &wire(1, 0, 1, &[]));
    assert_eq!(c.data_header(&data), None);
    one(&mut c, &wire(9, 4, 1, &[]));
    assert_eq!(c.receive(&data[..1]), (1, Ok(None)));
    assert_eq!(c.data_header(&data), None);

    assert_eq!(c.data_prefix(1, true, 16385), Err(SendError::Invalid));
    c.data_prefix(1, true, 16384).unwrap();
    assert_eq!(c.pending(), &data[..9]);
    assert!(c.advance(1));
    assert_eq!(c.data_prefix(1, false, 1), Err(SendError::Busy));
    assert_eq!(c.pending(), &data[1..9]);
}

#[test]
fn batch_respects_settings_size_and_partial_writes() {
    let mut c = Codec::new();
    assert_eq!(c.append(0, 1, 1, &[]), Err(SendError::Busy));
    assert!(c.advance(c.pending().len()));
    c.send(1, 4, 1, b"x").unwrap();
    assert_eq!(c.append(4, 1, 0, &[]), Err(SendError::Invalid));
    assert_eq!(c.append(0, 0, 0, b"a"), Err(SendError::Invalid));
    assert_eq!(c.pending(), wire(1, 4, 1, b"x"));
    c.append(0, 0, 1, &[7; 16384 - 10]).unwrap();
    assert_eq!(c.pending().len(), 16384 + 9);
    assert_eq!(c.append(0, 1, 1, &[]), Err(SendError::Busy));
    assert!(c.advance(c.pending().len()));
    c.send(1, 4, 3, b"y").unwrap();
    assert!(c.advance(1));
    assert_eq!(c.append(0, 1, 3, &[]), Err(SendError::Busy));
    assert_eq!(c.pending(), &wire(1, 4, 3, b"y")[1..]);
}

#[test]
fn short_writes_cannot_interleave() {
    let mut c = Codec::new();
    let initial = settings(&[(3, 100), (9, 1)]);
    assert_eq!(c.pending(), initial);
    for pos in 0..initial.len() {
        assert_eq!(c.send(1, 0, 1, b"head"), Err(SendError::Busy));
        assert!(!c.advance(usize::MAX));
        assert!(c.advance(0));
        assert_eq!(c.pending(), &initial[pos..]);
        assert!(!c.awaiting_ack());
        assert!(c.advance(1));
    }
    c.send(1, 0, 1, b"head").unwrap();
    assert_eq!(c.pending(), wire(1, 0, 1, b"head"));
    assert!(c.advance(13));
    assert_eq!(c.send(6, 1, 0, &[0; 8]), Err(SendError::Invalid));
    assert_eq!(c.send(9, 4, 3, &[]), Err(SendError::Invalid));
    c.send(9, 4, 1, &[]).unwrap();
    assert!(c.advance(9));
    assert_eq!(c.send(8, 0, 1, &[0; 4]), Err(SendError::Invalid));
    c.send(0, 1, 1, b"end").unwrap();
}
