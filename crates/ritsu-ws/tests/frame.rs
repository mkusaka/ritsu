#[path = "common/properties.rs"]
mod properties;
use properties::{incremental, reference, Outcome};
use ritsu_ws::{
    frame::{
        apply_mask, Decoder, EncodeError, Encoder, Event, Limits, Opcode, ProtocolError as E, Role,
    },
    CloseCode, CloseFrame, Message,
};

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_frame = 70_000;
    limits.max_message = 100_000;
    limits
}
const KEY: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];

/// Compare the reference with every single split and with single bytes.
fn check_all_splits(role: Role, bytes: &[u8]) -> Outcome {
    let expected = reference(role, limits(), bytes);
    for cut in 0..=bytes.len() {
        assert_eq!(
            incremental(role, limits(), bytes, &[cut]),
            expected,
            "split at {cut}"
        );
    }
    let every: Vec<usize> = (1..bytes.len()).collect();
    assert_eq!(incremental(role, limits(), bytes, &every), expected);
    expected
}

fn encode(role: Role, frames: &[(bool, Opcode, &[u8])]) -> Vec<u8> {
    let mut encoder = Encoder::new(role);
    let mut out = Vec::new();
    for (fin, opcode, payload) in frames {
        let key = (role == Role::Client).then_some(KEY);
        encoder
            .encode(*fin, *opcode, payload, key, &mut out)
            .unwrap();
    }
    out
}

#[test]
fn examples_from_the_rfc() {
    let hello = Event::Message(Message::Text("Hello".into()));
    let cases: [(Role, &[u8], Event); 5] = [
        (Role::Client, b"\x81\x05Hello", hello.clone()),
        (
            Role::Server,
            b"\x81\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58",
            hello.clone(),
        ),
        (Role::Client, b"\x01\x03Hel\x80\x02lo", hello),
        (Role::Client, b"\x89\x05Hello", Event::Ping(b"Hello".into())),
        (
            Role::Server,
            b"\x8a\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58",
            Event::Pong(b"Hello".into()),
        ),
    ];
    for (role, bytes, event) in cases {
        assert_eq!(check_all_splits(role, bytes), (vec![event], None, true));
    }
    assert_eq!(
        encode(Role::Client, &[(true, Opcode::Text, b"Hello")]),
        b"\x81\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58"
    );
    assert_eq!(
        encode(Role::Server, &[(true, Opcode::Text, b"Hello")]),
        b"\x81\x05Hello"
    );
}

#[test]
fn short_masked_headers_leave_the_next_frame_and_keep_both_limits() {
    let payload = [42; 125];
    let mut bytes = encode(
        Role::Client,
        &[(true, Opcode::Binary, &payload), (true, Opcode::Text, b"")],
    );
    assert_eq!(
        check_all_splits(Role::Server, &bytes),
        (
            vec![
                Event::Message(Message::Binary(payload.into())),
                Event::Message(Message::Text(String::new())),
            ],
            None,
            true,
        )
    );
    for (max_frame, max_message, error) in
        [(124, 125, E::FrameTooBig), (125, 124, E::MessageTooBig)]
    {
        let mut limits = limits();
        limits.max_frame = max_frame;
        limits.max_message = max_message;
        // Reject as soon as the length is known, whether or not the key is here.
        for end in [2, bytes.len()] {
            assert_eq!(
                Decoder::new(Role::Server, limits).decode(&mut bytes[..end]),
                Err(error)
            );
        }
    }
}

#[test]
fn complete_short_binary_keeps_the_next_error_and_fragment_state() {
    let mut bytes = encode(
        Role::Client,
        &[
            (true, Opcode::Binary, b"\0\xff\0\xff"),
            (true, Opcode::Binary, b""),
        ],
    );
    bytes.extend_from_slice(b"\x89\x00"); // An unmasked ping, after both data messages.
    let (events, error, _) = check_all_splits(Role::Server, &bytes);
    assert_eq!(
        events,
        [
            Event::Message(Message::Binary(b"\0\xff\0\xff".to_vec())),
            Event::Message(Message::Binary(Vec::new())),
        ]
    );
    assert_eq!(error, Some(E::Unmasked));

    let mut fragmented = encode(Role::Client, &[(false, Opcode::Binary, b"part")]);
    fragmented.extend_from_slice(&bytes);
    let (events, error, _) = check_all_splits(Role::Server, &fragmented);
    assert!(events.is_empty());
    assert_eq!(error, Some(E::UnfinishedMessage));
}

#[test]
fn a_complete_short_binary_frame_cannot_follow_a_close_or_an_error() {
    let binary = b"\x82\x81\0\0\0\0x";
    let mut decoder = Decoder::new(Role::Server, limits());
    assert_eq!(
        decoder.decode(&mut b"\x88\x80\0\0\0\0".to_vec()),
        Ok((6, Some(Event::Close(None))))
    );
    assert!(matches!(
        decoder.decode(&mut binary.to_vec()),
        Ok((_, None))
    ));
    // One error from the header and one from the payload.
    for (bytes, error) in [
        (&b"\x89\x00"[..], E::Unmasked),
        (b"\x81\x81\0\0\0\0\xff", E::InvalidUtf8),
    ] {
        let mut decoder = Decoder::new(Role::Server, limits());
        for bytes in [bytes, binary] {
            assert_eq!(decoder.decode(&mut bytes.to_vec()), Err(error));
        }
    }
}

#[test]
fn control_frames_interleave_with_fragments_at_every_split() {
    for (from, to) in [(Role::Client, Role::Server), (Role::Server, Role::Client)] {
        let text = "a\u{20ac}\u{1f600}".as_bytes();
        let close = CloseFrame::new(CloseCode::GOING_AWAY, "bye \u{e9}").unwrap();
        let bytes = encode(
            from,
            &[
                (false, Opcode::Text, &text[..2]),
                (true, Opcode::Ping, b"1"),
                (false, Opcode::Continuation, b""),
                (true, Opcode::Pong, b""),
                (true, Opcode::Continuation, &text[2..]),
                (true, Opcode::Binary, &[7; 126]),
                (true, Opcode::Text, b""),
                (true, Opcode::Close, &close.to_bytes()),
            ],
        );
        let mut trailing = bytes.clone();
        trailing.extend(b"\xff\xff ignored after close");
        for bytes in [bytes, trailing] {
            let (events, error, idle) = check_all_splits(to, &bytes);
            assert_eq!((error, idle), (None, true));
            assert_eq!(
                events,
                [
                    Event::Ping(b"1".into()),
                    Event::Pong(vec![]),
                    Event::Message(Message::Text("a\u{20ac}\u{1f600}".into())),
                    Event::Message(Message::Binary(vec![7; 126])),
                    Event::Message(Message::Text(String::new())),
                    Event::Close(Some(close.clone())),
                ]
            );
        }
    }
}

#[test]
fn lengths_use_the_shortest_form() {
    for (length, header) in [(0, 2), (125, 2), (126, 4), (65_535, 4), (65_536, 10)] {
        let payload = vec![0x5a; length];
        for (from, to, extra) in [
            (Role::Server, Role::Client, 0),
            (Role::Client, Role::Server, 4),
        ] {
            let bytes = encode(from, &[(true, Opcode::Binary, &payload)]);
            assert_eq!(bytes.len(), header + extra + length);
            for cut in 0..=header + extra + 1 {
                let (events, error, _) = incremental(to, limits(), &bytes, &[cut.min(bytes.len())]);
                assert_eq!(error, None);
                assert_eq!(events, [Event::Message(Message::Binary(payload.clone()))]);
            }
        }
    }
}

#[test]
fn an_error_has_no_consumption_count() {
    let mut whole = Decoder::new(Role::Client, limits());
    let mut parts = Decoder::new(Role::Client, limits());
    let mut wire = [0x81, 1, 0xff];
    assert_eq!(whole.decode(&mut wire), Err(E::InvalidUtf8));
    assert_eq!(parts.decode(&mut wire[..2]), Ok((2, None)));
    assert_eq!(parts.decode(&mut wire[2..]), Err(E::InvalidUtf8));
    for decoder in [&mut whole, &mut parts] {
        assert_eq!(decoder.decode(&mut []), Err(E::InvalidUtf8));
        assert_eq!(decoder.decode(&mut [0x82, 0]), Err(E::InvalidUtf8));
    }
}

#[test]
fn malformed_corpus() {
    // Frames as a client receives them, so none is masked.
    let cases: &[(&[u8], E)] = &[
        (b"\xc1\x00", E::ReservedBits),
        (b"\xa1\x00", E::ReservedBits),
        (b"\x91\x00", E::ReservedBits),
        (b"\x83\x00", E::UnknownOpcode(3)),
        (b"\x87\x00", E::UnknownOpcode(7)),
        (b"\x8b\x00", E::UnknownOpcode(11)),
        (b"\x8f\x00", E::UnknownOpcode(15)),
        (b"\x09\x00", E::FragmentedControl),
        (b"\x08\x00", E::FragmentedControl),
        (b"\x89\x7e\x00\x7e", E::ControlTooLong),
        (b"\x88\x7f", E::ControlTooLong),
        (b"\x81\x80\x00\x00\x00\x00", E::Masked),
        (b"\x82\x7e\x00\x7d", E::NonMinimalLength),
        (
            b"\x82\x7f\x00\x00\x00\x00\x00\x00\xff\xff",
            E::NonMinimalLength,
        ),
        (
            b"\x82\x7f\x80\x00\x00\x00\x00\x00\x00\x00",
            E::LengthOverflow,
        ),
        (b"\x82\x7f\x7f\xff\xff\xff\xff\xff\xff\xff", E::FrameTooBig),
        (b"\x82\x7f\x00\x00\x00\x00\x00\x01\x11\x71", E::FrameTooBig),
        (b"\x80\x00", E::UnexpectedContinuation),
        (b"\x81\x00\x80\x00", E::UnexpectedContinuation),
        (b"\x01\x00\x81\x00", E::UnfinishedMessage),
        (b"\x02\x00\x02\x00", E::UnfinishedMessage),
        (b"\x81\x01\xff", E::InvalidUtf8),
        (b"\x81\x02\xe2\x82", E::InvalidUtf8),
        (b"\x01\x01\xe2\x80\x01a", E::InvalidUtf8),
        // Certain before the frame is complete.
        (b"\x81\x7d\xed\xa0", E::InvalidUtf8),
        (b"\x88\x01\x03", E::TruncatedCloseCode),
        (b"\x88\x02\x03\xe7", E::InvalidCloseCode(999)),
        (b"\x88\x02\x03\xec", E::InvalidCloseCode(1004)),
        (b"\x88\x02\x03\xed", E::InvalidCloseCode(1005)),
        (b"\x88\x02\x03\xee", E::InvalidCloseCode(1006)),
        (b"\x88\x02\x03\xf7", E::InvalidCloseCode(1015)),
        (b"\x88\x02\x0b\xb7", E::InvalidCloseCode(2999)),
        (b"\x88\x02\x13\x88", E::InvalidCloseCode(5000)),
        (b"\x88\x03\x03\xe8\xff", E::InvalidUtf8),
    ];
    for (bytes, error) in cases {
        let (_, found, _) = check_all_splits(Role::Client, bytes);
        assert_eq!(found, Some(*error), "{bytes:x?}");
    }
    assert_eq!(
        check_all_splits(Role::Server, b"\x81\x00").1,
        Some(E::Unmasked)
    );
    assert_eq!(E::MessageTooBig.close_code().get(), 1009);
    assert_eq!(E::InvalidUtf8.close_code().get(), 1007);
    assert_eq!(E::Masked.close_code().get(), 1002);
}

#[test]
fn limits_apply_to_headers_and_across_fragments() {
    let mut limits = Limits::default();
    limits.max_frame = 4;
    limits.max_message = 6;
    let run = |bytes: &[u8]| incremental(Role::Client, limits, bytes, &[]);
    assert_eq!(run(b"\x82\x04abcd").1, None);
    assert_eq!(run(b"\x82\x05").1, Some(E::FrameTooBig));
    assert_eq!(run(b"\x02\x04abcd\x80\x02ef").1, None);
    assert_eq!(run(b"\x02\x04abcd\x80\x03").1, Some(E::MessageTooBig));
    // Control frames count toward neither. The next message starts at zero.
    assert_eq!(
        run(b"\x02\x04abcd\x89\x06abcdef\x80\x02ef\x82\x04abcd").1,
        None
    );
}

#[test]
fn encoder_refuses_invalid_sequences_without_output() {
    let mut out = Vec::new();
    let mut e = Encoder::new(Role::Server);
    let mut put = |fin, opcode, payload: &[u8], key| {
        let before = out.len();
        let result = e.encode(fin, opcode, payload, key, &mut out);
        assert_eq!(result.is_ok(), out.len() > before);
        result.err()
    };
    use Opcode::*;
    assert_eq!(
        put(true, Continuation, b"", None),
        Some(EncodeError::UnexpectedContinuation)
    );
    assert_eq!(
        put(false, Ping, b"", None),
        Some(EncodeError::FragmentedControl)
    );
    assert_eq!(
        put(true, Ping, &[0; 126], None),
        Some(EncodeError::ControlTooLong)
    );
    assert_eq!(
        put(true, Text, b"", Some(KEY)),
        Some(EncodeError::MaskMismatch)
    );
    assert_eq!(put(false, Text, b"a", None), None);
    assert_eq!(
        put(true, Binary, b"", None),
        Some(EncodeError::UnfinishedMessage)
    );
    assert_eq!(put(true, Ping, &[0; 125], None), None);
    assert_eq!(put(true, Continuation, b"b", None), None);
    assert_eq!(put(true, Close, b"", None), None);
    assert_eq!(put(true, Text, b"", None), Some(EncodeError::Closed));
    let mut client = Encoder::new(Role::Client);
    assert_eq!(
        client.encode(true, Text, b"", None, &mut Vec::new()),
        Err(EncodeError::MaskMismatch)
    );
    assert!(CloseFrame::new(CloseCode::NORMAL, "x".repeat(124)).is_err());
}

#[test]
fn mask_phase_is_independent_of_storage_alignment() {
    for start in 0..16 {
        for len in 0..=145 {
            for offset in [0, 1, 2, usize::MAX] {
                let plain = std::array::from_fn::<_, 161, _>(|i| i as u8);
                let mut bytes = plain;
                let mut expected = plain;
                for (i, byte) in expected[start..start + len].iter_mut().enumerate() {
                    *byte ^= KEY[(offset % 4 + i) % 4];
                }
                apply_mask(KEY, offset, &mut bytes[start..start + len]);
                assert_eq!(bytes, expected);
                apply_mask(KEY, offset, &mut bytes[start..start + len]);
                assert_eq!(bytes, plain);
            }
        }
    }
}

#[test]
fn masking_is_independent_of_the_split() {
    let plain: Vec<u8> = (0..100).collect();
    let mut whole = plain.clone();
    apply_mask(KEY, 0, &mut whole);
    for (i, byte) in whole.iter().enumerate() {
        assert_eq!(*byte, plain[i] ^ KEY[i % 4]);
    }
    for cut in 0..=100 {
        let mut parts = plain.clone();
        let (left, right) = parts.split_at_mut(cut);
        apply_mask(KEY, 0, left);
        apply_mask(KEY, cut, right);
        assert_eq!(parts, whole);
    }
}
