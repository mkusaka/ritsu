mod common;
use common::Rng;
use ritsu_ws::{
    frame::{
        apply_mask, Decoder, EncodeError, Encoder, Event, Limits, Opcode, ProtocolError as E, Role,
    },
    CloseCode, CloseFrame, Message,
};

const LIMITS: Limits = Limits {
    max_frame: 70_000,
    max_message: 100_000,
};
const KEY: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];

type Outcome = (Vec<Event>, Option<E>, bool);

/// Decode pieces that end at the given positions.
fn incremental(role: Role, limits: Limits, bytes: &[u8], cuts: &[usize]) -> Outcome {
    let mut decoder = Decoder::new(role, limits);
    let mut events = Vec::new();
    let mut start = 0;
    for end in cuts.iter().copied().chain([bytes.len()]) {
        let mut piece = bytes[start..end].to_vec();
        start = end;
        let mut used = 0;
        while used < piece.len() {
            match decoder.decode(&mut piece[used..]) {
                Ok((n, event)) => {
                    used += n;
                    assert!(event.is_some() || used == piece.len());
                    events.extend(event);
                }
                Err(error) => {
                    assert_eq!(decoder.decode(&mut [0x81]), Err(error), "errors are final");
                    return (events, Some(error), false);
                }
            }
        }
    }
    let idle = decoder.is_idle();
    (events, None, idle)
}

/// A direct reading of RFC 6455 section 5 over the whole input. It shares no
/// code with the decoder. The flag tells whether input ended between messages.
fn reference(role: Role, limits: Limits, bytes: &[u8]) -> Outcome {
    let mut events = Vec::new();
    let mut open: Option<(bool, Vec<u8>)> = None;
    let mut at = 0;
    macro_rules! fail {
        ($error:expr) => {
            return (events, Some($error), false)
        };
    }
    macro_rules! need {
        ($range:expr) => {
            match bytes.get($range) {
                Some(found) => found,
                None => return (events, None, false),
            }
        };
    }
    while at < bytes.len() {
        let b0 = bytes[at];
        let (fin, code) = (b0 >= 128, b0 % 16);
        let reserved = (b0 / 16) % 8;
        if reserved != 0 {
            fail!(E::ReservedBits);
        }
        if ![0, 1, 2, 8, 9, 10].contains(&code) {
            fail!(E::UnknownOpcode(code));
        }
        let control = code >= 8;
        if control && !fin {
            fail!(E::FragmentedControl);
        }
        if code == 0 && open.is_none() {
            fail!(E::UnexpectedContinuation);
        }
        if (code == 1 || code == 2) && open.is_some() {
            fail!(E::UnfinishedMessage);
        }
        let b1 = need!(at + 1..at + 2)[0];
        match role {
            Role::Server if b1 < 128 => fail!(E::Unmasked),
            Role::Client if b1 >= 128 => fail!(E::Masked),
            _ => {}
        }
        let (length, mut next) = match b1 % 128 {
            126 | 127 if control => fail!(E::ControlTooLong),
            126 => {
                let raw = need!(at + 2..at + 4);
                let length = u64::from(raw[0]) * 256 + u64::from(raw[1]);
                if length < 126 {
                    fail!(E::NonMinimalLength);
                }
                (length, at + 4)
            }
            127 => {
                let raw = need!(at + 2..at + 10);
                let length = u64::from_be_bytes(raw.try_into().unwrap());
                if length > i64::MAX as u64 {
                    fail!(E::LengthOverflow);
                }
                if length < 65_536 {
                    fail!(E::NonMinimalLength);
                }
                (length, at + 10)
            }
            short => (u64::from(short), at + 2),
        };
        if !control {
            if length > limits.max_frame as u64 {
                fail!(E::FrameTooBig);
            }
            let before = open.as_ref().map_or(0, |(_, data)| data.len() as u64);
            if before + length > limits.max_message as u64 {
                fail!(E::MessageTooBig);
            }
        }
        let mut key = [0; 4];
        if role == Role::Server {
            key.copy_from_slice(need!(next..next + 4));
            next += 4;
        }
        let end = (next as u64 + length).min(bytes.len() as u64) as usize;
        let whole = (end - next) as u64 == length;
        let payload: Vec<u8> = (next..end)
            .map(|i| bytes[i] ^ key[(i - next) % 4])
            .collect();
        at = end;
        if control {
            if !whole {
                return (events, None, false);
            }
            match code {
                9 => events.push(Event::Ping(payload)),
                10 => events.push(Event::Pong(payload)),
                _ => {
                    let status = match payload.len() {
                        0 => None,
                        1 => fail!(E::TruncatedCloseCode),
                        _ => {
                            let code = u16::from(payload[0]) * 256 + u16::from(payload[1]);
                            let Some(known) = CloseCode::new(code) else {
                                fail!(E::InvalidCloseCode(code))
                            };
                            let Ok(reason) = String::from_utf8(payload[2..].to_vec()) else {
                                fail!(E::InvalidUtf8)
                            };
                            Some(CloseFrame::new(known, reason).unwrap())
                        }
                    };
                    events.push(Event::Close(status));
                    return (events, None, true);
                }
            }
            continue;
        }
        let (text, data) = open.get_or_insert_with(|| (code == 1, Vec::new()));
        data.extend(payload);
        if *text {
            if let Err(error) = std::str::from_utf8(data) {
                if error.error_len().is_some() || (whole && fin) {
                    fail!(E::InvalidUtf8);
                }
            }
        }
        if !whole {
            return (events, None, false);
        }
        if fin {
            let (text, data) = open.take().unwrap();
            events.push(Event::Message(if text {
                Message::Text(String::from_utf8(data).unwrap())
            } else {
                Message::Binary(data)
            }));
        }
    }
    let idle = open.is_none();
    (events, None, idle)
}

/// Compare the reference with every single split and with single bytes.
fn check_all_splits(role: Role, bytes: &[u8]) -> Outcome {
    let expected = reference(role, LIMITS, bytes);
    for cut in 0..=bytes.len() {
        assert_eq!(
            incremental(role, LIMITS, bytes, &[cut]),
            expected,
            "split at {cut}"
        );
    }
    let every: Vec<usize> = (1..bytes.len()).collect();
    assert_eq!(incremental(role, LIMITS, bytes, &every), expected);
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
        let bytes = encode(Role::Server, &[(true, Opcode::Binary, &payload)]);
        assert_eq!(bytes.len(), header + length);
        for cut in 0..=header + 1 {
            let (events, error, _) =
                incremental(Role::Client, LIMITS, &bytes, &[cut.min(bytes.len())]);
            assert_eq!(error, None);
            assert_eq!(events, [Event::Message(Message::Binary(payload.clone()))]);
        }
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
    let limits = Limits {
        max_frame: 4,
        max_message: 6,
    };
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

fn random_stream(rng: &mut Rng, role: Role) -> Vec<u8> {
    let mut encoder = Encoder::new(role);
    let mut out = Vec::new();
    for _ in 0..rng.below(8) {
        let text = rng.chance(2);
        let size = if rng.chance(30) {
            66_000
        } else {
            rng.below(200)
        };
        let data = if text {
            rng.text(size / 3).into_bytes()
        } else {
            rng.bytes(size)
        };
        let mut opcode = if text { Opcode::Text } else { Opcode::Binary };
        let mut rest = data.as_slice();
        loop {
            let (part, tail) = rest.split_at(rng.below(rest.len() + 1));
            let (part, tail) = if rng.chance(2) {
                (rest, &[][..])
            } else {
                (part, tail)
            };
            let key =
                |rng: &mut Rng| (role == Role::Client).then(|| rng.bytes(4).try_into().unwrap());
            if rng.chance(4) {
                let n = rng.below(126);
                let (control, payload) = (rng.chance(2), rng.bytes(n));
                let kind = if control { Opcode::Ping } else { Opcode::Pong };
                let key = key(rng);
                encoder.encode(true, kind, &payload, key, &mut out).unwrap();
            }
            let key = key(rng);
            encoder
                .encode(tail.is_empty(), opcode, part, key, &mut out)
                .unwrap();
            opcode = Opcode::Continuation;
            rest = tail;
            if rest.is_empty() {
                break;
            }
        }
    }
    if rng.chance(3) {
        let key = (role == Role::Client).then_some(KEY);
        encoder
            .encode(true, Opcode::Close, b"\x03\xe8done", key, &mut out)
            .unwrap();
    }
    out
}

#[test]
fn random_streams_agree_with_the_reference() {
    let mut failures = 0;
    let mut events = 0;
    for seed in 0..2_000 {
        let mut rng = Rng::new(seed);
        let (from, to) = if rng.chance(2) {
            (Role::Client, Role::Server)
        } else {
            (Role::Server, Role::Client)
        };
        let mut bytes = random_stream(&mut rng, from);
        // Two thirds of the inputs are damaged or pure noise.
        match rng.below(3) {
            0 => {}
            1 if !bytes.is_empty() => {
                for _ in 0..=rng.below(3) {
                    let at = rng.below(bytes.len());
                    bytes[at] ^= 1 << rng.below(8);
                }
                if rng.chance(2) {
                    bytes.truncate(rng.below(bytes.len() + 1));
                }
            }
            _ => {
                let n = rng.below(40);
                bytes = rng.bytes(n);
            }
        }
        let mut cuts: Vec<usize> = (0..rng.below(12))
            .map(|_| rng.below(bytes.len() + 1))
            .collect();
        cuts.sort_unstable();
        let expected = reference(to, LIMITS, &bytes);
        let found = incremental(to, LIMITS, &bytes, &cuts);
        assert!(found == expected, "seed {seed}: {found:?} != {expected:?}");
        failures += usize::from(expected.1.is_some());
        events += expected.0.len();
    }
    // Guard against a generator that stops producing interesting input.
    assert!(failures > 500 && events > 2_000, "{failures} {events}");
}
