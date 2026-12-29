//! Client event replays, not captures. Sources and synthetic loads: docs/http2-design.md.
use ritsu_http_proto::h2::{
    frame::{Codec, Frame, Payload, PREFACE},
    hpack::{self, Block, Field},
    streams::{Action, Error, Key, Streams},
};

// GET https://a/ and a literal Priority field (not the legacy HEADERS flag).
const HEAD: &[u8] = b"\x82\x87\x84\x01\x01a\x00\x08priority\x03u=3";

fn input<'a>(
    s: &mut Streams,
    stream: u32,
    flags: u8,
    payload: Payload<'a>,
) -> Result<Action<'a>, Error> {
    let len = match payload {
        Payload::Headers(b) | Payload::Continuation(b) | Payload::Data(b) => b.len(),
        Payload::PriorityUpdate(_, b) => 4 + b.len(),
        Payload::Ping(_) => 8,
        Payload::Reset(_) | Payload::WindowUpdate(_) => 4,
        _ => unreachable!(),
    };
    s.receive(
        Frame {
            stream,
            flags,
            payload,
            len,
        },
        true,
    )
    .map(|(action, _)| action)
}

fn open(s: &mut Streams, id: u32, end: bool) -> Key {
    let head = if end { HEAD } else { b"\x83\x87\x84\x01\x01a" };
    let Ok(Action::Open(key, ended)) = input(s, id, 4 | u8::from(end), Payload::Headers(head))
    else {
        panic!("request {id} did not open");
    };
    assert_eq!((key.id(), ended), (id, end));
    key
}

#[test]
fn retired_frames_preserve_connection_state_without_delivery() {
    for reset in [false, true] {
        let mut s = Streams::new(1);
        s.grant(None);
        let key = open(&mut s, 1, !reset);
        if reset {
            assert_eq!(
                input(&mut s, 1, 0, Payload::Reset(8)),
                Ok(Action::Cancelled(key, 8))
            );
        } else {
            assert!(s.commit(key, 0, true));
        }
        assert_eq!(
            input(&mut s, 1, 1, Payload::Data(b"test")),
            Ok(Action::None)
        );
        assert_eq!(s.grant(None), 4);
        assert_eq!(s.grant(Some(key)), 0);

        // Insert :authority=a on the discarded stream; reference entry 62 on 3.
        let late = Payload::Headers(b"\x82\x87\x84\x41\x01a");
        assert_eq!(input(&mut s, 1, 5, late), Ok(Action::None));
        assert!(matches!(
            input(&mut s, 3, 5, Payload::Headers(b"\x82\x87\x84\xbe")),
            Ok(Action::Open(_, true))
        ));
    }
}

#[test]
fn legacy_self_dependencies_do_not_change_stream_state() {
    let mut s = Streams::new(1);
    let mut codec = Codec::new();
    assert!(codec.receive(PREFACE).1.unwrap().is_none());
    for bytes in [
        &b"\0\0\0\x04\0\0\0\0\0"[..],
        b"\0\0\x05\x02\0\0\0\0\x01\0\0\0\x01\xff",
        b"\0\0\x0b\x01\x25\0\0\0\x01\0\0\0\x01\xff\x82\x87\x84\x01\x01a",
    ] {
        let frame = codec.receive(bytes).1.unwrap().unwrap();
        let action = s.receive(frame, true).unwrap().0;
        match bytes[3] {
            4 => assert_eq!(action, Action::Ack),
            2 => assert_eq!(action, Action::None),
            _ => assert!(matches!(action, Action::Open(key, true) if key.id() == 1)),
        }
    }
}

#[test]
fn hpack_integer_boundaries() {
    // RFC 7541 §5.1: a full seven-bit prefix needs a zero remainder.
    let field = Field {
        name: b":authority".to_vec(),
        value: vec![b'a'; 127],
        sensitive: false,
    };
    let bytes = hpack::encode(Block::Head, &[field]).unwrap();
    assert_eq!(&bytes[..3], &[1, 127, 0]);

    // A table size of 31 + 2^32 must not truncate to 31 on a 32-bit host.
    let update = [0x3f, 0x80, 0x80, 0x80, 0x80, 0x10];
    assert!(matches!(
        hpack::Decoder::default().decode(Block::Head, &update),
        Err(hpack::Error::Compression)
    ));
}

#[test]
fn malformed_authorities_reset_only_the_stream() {
    for head in [
        &b"\x82\x87\x84\x01\x04:443"[..], // GET with an empty host
        b"\x02\x07CONNECT\x01\x04www1",   // A final digit alone is not a port.
    ] {
        assert_eq!(
            input(&mut Streams::new(1), 1, 5, Payload::Headers(head)),
            Ok(Action::Reset(1, Error::Protocol)),
            "{head:?}"
        );
    }
}

#[test]
fn invalid_header_block_stream_ids_are_connection_errors() {
    let mut s = Streams::new(1);
    assert_eq!(
        input(&mut s, 2, 0, Payload::Headers(HEAD)),
        Err(Error::Protocol)
    );

    let mut s = Streams::new(1);
    assert_eq!(
        input(&mut s, 1, 0, Payload::Headers(HEAD)),
        Ok(Action::None)
    );
    assert_eq!(
        input(&mut s, 3, 4, Payload::Continuation(&[])),
        Err(Error::Protocol)
    );
}

#[test]
fn priority_field_and_update_in_flight_at_goaway() {
    let mut s = Streams::new(1);
    let live = open(&mut s, 1, true);
    assert_eq!(s.stop(), 1);
    for id in (3..=201).step_by(2) {
        assert_eq!(
            input(&mut s, 0, 0, Payload::PriorityUpdate(id, b"u=3")),
            Ok(Action::None)
        );
        assert_eq!(
            input(&mut s, id, 5, Payload::Headers(HEAD)),
            Ok(Action::None)
        );
    }
    assert_eq!(s.stop(), 1);
    assert!(s.commit(live, 0, true));
}

#[test]
fn optimistic_requests_before_settings_ack() {
    let mut s = Streams::new(1);
    s.settings_written();
    for id in (1..200).step_by(2) {
        open(&mut s, id, true);
    }
    for id in (201..329).step_by(2) {
        assert_eq!(
            input(&mut s, id, 5, Payload::Headers(HEAD)),
            Ok(Action::Reset(id, Error::Refused))
        );
        s.control_sent();
    }
    assert_eq!(
        input(&mut s, 329, 5, Payload::Headers(HEAD)),
        Err(Error::EnhanceYourCalm)
    );
}

#[test]
fn stop_after_first_optimistic_refusal_preserves_admitted_work() {
    let mut s = Streams::new(1);
    s.settings_written();
    let keys: Vec<_> = (1..200)
        .step_by(2)
        .map(|id| open(&mut s, id, true))
        .collect();
    assert_eq!(
        input(&mut s, 201, 5, Payload::Headers(HEAD)),
        Ok(Action::Reset(201, Error::Refused))
    );
    s.control_sent();
    assert_eq!(s.stop(), 199);
    for id in (203..=329).step_by(2) {
        assert_eq!(
            input(&mut s, id, 5, Payload::Headers(HEAD)),
            Ok(Action::None)
        );
    }
    for key in keys {
        assert!(s.commit(key, 0, true));
    }
}

#[test]
fn handler_holds_entire_upload_window() {
    for release in [false, true] {
        let mut s = Streams::new(1);
        let key = open(&mut s, 1, false);
        assert_eq!(s.grant(None), (1 << 20) - 65_535);
        for n in [16_384, 16_384, 16_384, 16_383] {
            let body = &vec![0; n];
            assert_eq!(
                input(&mut s, 1, 0, Payload::Data(body)),
                Ok(Action::Data(key, body, false))
            );
        }
        assert_eq!(s.grant(Some(key)), 0);
        assert_eq!(s.tick(29_999), Ok(Action::None));
        if release {
            assert_eq!(s.consume(key, 65_535), 65_535);
            assert_eq!(s.grant(Some(key)), 65_535);
            assert_eq!(
                input(&mut s, 1, 1, Payload::Data(b"x")),
                Ok(Action::Data(key, b"x", true))
            );
            assert_eq!(s.tick(30_000), Ok(Action::None));
        } else {
            assert_eq!(s.tick(30_000), Ok(Action::Reset(1, Error::Cancel)));
            assert_eq!(s.grant(None), 65_535);
        }
    }
}

#[test]
fn empty_final_data_after_upload() {
    let mut s = Streams::new(1);
    let key = open(&mut s, 1, false);
    assert_eq!(
        input(&mut s, 1, 0, Payload::Data(b"abc")),
        Ok(Action::Data(key, b"abc", false))
    );
    assert_eq!(
        input(&mut s, 1, 1, Payload::Data(&[])),
        Ok(Action::Data(key, &[], true))
    );
    assert!(s.commit(key, 0, true));
}

#[test]
fn navigation_cancels_outstanding_requests() {
    let mut s = Streams::new(1);
    let keys: Vec<_> = (1..=129)
        .step_by(2)
        .map(|id| open(&mut s, id, true))
        .collect();
    for key in &keys[..64] {
        assert_eq!(
            input(&mut s, key.id(), 0, Payload::Reset(8)),
            Ok(Action::Cancelled(*key, 8))
        );
        assert!(!s.queue(*key, 1));
    }
    assert_eq!(
        input(&mut s, 129, 0, Payload::Reset(8)),
        Err(Error::EnhanceYourCalm)
    );
}

const BDP: [u8; 8] = [2, 4, 16, 16, 9, 14, 7, 7];

#[test]
fn bdp_probe_after_each_small_response_chunk() {
    // gRPC-Go v1.75.0: each ACK precedes the next DATA. The sample is
    // too small for window growth; reads return stream credit at 65535/4.
    for gap in [63, 10, 1, 0] {
        let mut s = Streams::new(1);
        let key = open(&mut s, 1, true);
        for i in 0..if gap == 0 { 2048 } else { 2049 } {
            assert_eq!(s.tick(i * gap), Ok(Action::None));
            assert!(s.queue(key, 100) && s.commit(key, 100, false));
            assert_eq!(
                input(&mut s, 0, 0, Payload::WindowUpdate(100)),
                Ok(Action::None)
            );
            assert_eq!(
                input(&mut s, 0, 0, Payload::Ping(BDP)),
                Ok(Action::Pong(BDP)),
                "probe {} at {gap} ms intervals",
                i + 1
            );
            s.control_sent();
            if (i + 1) % 164 == 0 {
                assert_eq!(
                    input(&mut s, 1, 0, Payload::WindowUpdate(16_400)),
                    Ok(Action::None)
                );
            }
        }
        if gap == 0 {
            // Two tiny controls per sample; no refill in the same clock tick.
            assert!(s.queue(key, 100) && s.commit(key, 100, false));
            assert_eq!(
                input(&mut s, 0, 0, Payload::WindowUpdate(100)),
                Err(Error::EnhanceYourCalm)
            );
        }
    }
}

#[test]
fn bdp_payload_and_grants_cannot_mint_probes() {
    for (ack, chunks, allowed) in [(0, 0, 16), (0, 3, 17), (1, 3, 16)] {
        let mut s = Streams::new(1);
        let key = open(&mut s, 1, true);
        for _ in 0..chunks {
            assert!(s.queue(key, 100) && s.commit(key, 100, false));
        }
        // Several DATA frames before a probe buy at most one request, never an ACK.
        for _ in 0..allowed {
            assert_eq!(
                input(&mut s, 0, 0, Payload::WindowUpdate(100)),
                Ok(Action::None)
            );
            let action = input(&mut s, 0, ack, Payload::Ping(BDP)).unwrap();
            if ack == 0 {
                assert_eq!(action, Action::Pong(BDP));
                s.control_sent();
            } else {
                assert_eq!(action, Action::None);
            }
        }
        assert_eq!(
            input(&mut s, 0, ack, Payload::Ping(BDP)),
            Err(Error::EnhanceYourCalm)
        );
    }
}

#[test]
fn progress_probes_still_reserve_control_slots() {
    let mut s = Streams::new(1);
    let key = open(&mut s, 1, true);
    for _ in 0..128 {
        assert!(s.queue(key, 1) && s.commit(key, 1, false));
        assert_eq!(
            input(&mut s, 0, 0, Payload::Ping([0; 8])),
            Ok(Action::Pong([0; 8]))
        );
    }
    assert!(s.queue(key, 1) && s.commit(key, 1, false));
    assert_eq!(
        input(&mut s, 0, 0, Payload::Ping([0; 8])),
        Err(Error::EnhanceYourCalm)
    );
}

#[test]
fn window_growth_on_a_live_download() {
    let mut s = Streams::new(1);
    let mut codec = Codec::new();
    assert!(codec.receive(PREFACE).1.unwrap().is_none());
    let settings = codec
        .receive(&[0, 0, 0, 4, 0, 0, 0, 0, 0])
        .1
        .unwrap()
        .unwrap();
    assert_eq!(s.receive(settings, true).unwrap().0, Action::Ack);
    s.control_sent();
    let key = open(&mut s, 1, true);
    assert!(s.queue(key, 65_536));
    for _ in 0..3 {
        assert!(s.commit(key, 16_384, false));
    }
    assert_eq!(s.writable(key), 16_383);
    assert_eq!(
        input(&mut s, 0, 0, Payload::WindowUpdate(32_769)),
        Ok(Action::None)
    );
    assert_eq!(s.writable(key), 16_383);
    // INITIAL_WINDOW_SIZE grows from 65,535 to twice a 49,152-byte sample.
    let settings = codec
        .receive(&[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 1, 128, 0])
        .1
        .unwrap()
        .unwrap();
    assert_eq!(s.receive(settings, true).unwrap().0, Action::Ack);
    s.control_sent();
    assert_eq!(s.writable(key), 16_384);
    assert!(s.commit(key, 16_384, false));
    assert!(s.queue(key, 32_769));
    assert!(s.commit(key, 16_384, false) && s.commit(key, 16_384, false));
    assert_eq!(s.writable(key), 0);
    for id in [0, 1] {
        assert_eq!(
            input(&mut s, id, 0, Payload::WindowUpdate(1)),
            Ok(Action::None)
        );
    }
    assert!(s.commit(key, 1, true));
}
