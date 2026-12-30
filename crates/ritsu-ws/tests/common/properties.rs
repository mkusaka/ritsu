//! Properties of the frame codec and the handshake that hold for any input.
//! Shared by tests/frame.rs, tests/properties.rs and the fuzz targets in /fuzz.
#![allow(dead_code)]
use ritsu_ws::{
    frame::{Decoder, Encoder, Event, Limits, Opcode, ProtocolError as E, Role},
    handshake::{
        accept_key, ClientRequest, OriginPolicy, RequestReader, Scheme, ServerOptions,
        UpgradeRequest,
    },
    CloseCode, CloseFrame, Message,
};

/// Small enough that random input reaches every limit.
pub fn tight() -> Limits {
    let mut limits = Limits::default();
    limits.max_frame = 200;
    limits.max_message = 300;
    limits
}

pub const OPCODES: [Opcode; 6] = [
    Opcode::Continuation,
    Opcode::Text,
    Opcode::Binary,
    Opcode::Close,
    Opcode::Ping,
    Opcode::Pong,
];

/// Events, the error if any, and whether the input ended between messages.
pub type Outcome = (Vec<Event>, Option<E>, bool);

/// Decode pieces that end at the given positions.
pub fn incremental(role: Role, limits: Limits, bytes: &[u8], cuts: &[usize]) -> Outcome {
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
pub fn reference(role: Role, limits: Limits, bytes: &[u8]) -> Outcome {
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

/// Positions at which to split an input, from sizes that repeat until it ends.
/// Without a positive size, the input stays whole.
pub fn cuts(length: usize, sizes: &[u8]) -> Vec<usize> {
    let mut cuts = Vec::new();
    if sizes.iter().any(|&size| size > 0) {
        let mut at = 0;
        for &size in sizes.iter().cycle() {
            at += usize::from(size);
            if at >= length {
                break;
            }
            cuts.push(at);
        }
    }
    cuts
}

/// Decoding agrees with the reference for this split and in one piece, stays
/// within the limits, and what was received can be sent again.
pub fn frames(role: Role, limits: Limits, bytes: &[u8], sizes: &[u8]) -> Outcome {
    let expected = reference(role, limits, bytes);
    assert_eq!(incremental(role, limits, bytes, &[]), expected);
    let found = incremental(role, limits, bytes, &cuts(bytes.len(), sizes));
    assert_eq!(found, expected);

    let peer = match role {
        Role::Client => Role::Server,
        Role::Server => Role::Client,
    };
    let mut encoder = Encoder::new(peer);
    let mut out = Vec::new();
    for (index, event) in expected.0.iter().enumerate() {
        let (opcode, payload) = match event {
            Event::Message(Message::Text(text)) => (Opcode::Text, text.clone().into_bytes()),
            Event::Message(Message::Binary(data)) => (Opcode::Binary, data.clone()),
            Event::Ping(data) => (Opcode::Ping, data.clone()),
            Event::Pong(data) => (Opcode::Pong, data.clone()),
            Event::Close(status) => {
                let status = status.as_ref().map(CloseFrame::to_bytes);
                (Opcode::Close, status.unwrap_or_default())
            }
        };
        let limit = match opcode.is_control() {
            true => 125,
            false => limits.max_message,
        };
        assert!(payload.len() <= limit);
        let key = |n: usize| {
            let key = (index as u32 ^ n as u32).wrapping_mul(0x9e37_79b9);
            (peer == Role::Client).then_some(key.to_be_bytes())
        };
        let mut ends = Vec::new();
        if !opcode.is_control() {
            // Fragments that fit one by one may be too large for one frame.
            ends = cuts(payload.len(), sizes);
            ends.extend((limits.max_frame..payload.len()).step_by(limits.max_frame));
            ends.sort_unstable();
        }
        let (mut start, mut opcode) = (0, opcode);
        for end in ends {
            let part = &payload[start..end];
            encoder
                .encode(false, opcode, part, key(end), &mut out)
                .unwrap();
            (start, opcode) = (end, Opcode::Continuation);
        }
        let part = &payload[start..];
        encoder
            .encode(true, opcode, part, key(0), &mut out)
            .unwrap();
    }
    let events = expected.0.clone();
    let again = incremental(role, limits, &out, &cuts(out.len(), sizes));
    assert_eq!(again, (events, None, true));
    expected
}

/// The encoder accepts only sequences that a peer accepts, except for payloads
/// that it does not judge, and leaves the output alone otherwise.
pub fn sequence(role: Role, frames: &[(bool, Opcode, Vec<u8>)]) {
    let peer = match role {
        Role::Client => Role::Server,
        Role::Server => Role::Client,
    };
    let key = (role == Role::Client).then_some([1, 2, 3, 4]);
    let mut encoder = Encoder::new(role);
    let mut out = Vec::new();
    let mut messages = 0;
    for (fin, opcode, payload) in frames {
        let before = out.len();
        match encoder.encode(*fin, *opcode, payload, key, &mut out) {
            Ok(()) => messages += usize::from(*fin),
            Err(_) => assert_eq!(out.len(), before),
        }
    }
    let (events, error, _) = reference(peer, Limits::default(), &out);
    match error {
        None => assert_eq!(events.len(), messages),
        Some(E::InvalidUtf8 | E::TruncatedCloseCode | E::InvalidCloseCode(_)) => (),
        Some(other) => panic!("the encoder produced {other}"),
    }
}

/// Stands for the correct answer to the key of a client, which a fuzzer cannot
/// know. It has the same length.
const ANSWER: &[u8] = b"AAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// Both handshake parsers give the same result for this split.
pub fn handshake(input: &[u8], sizes: &[u8]) {
    let read = |cuts: &[usize]| {
        let mut reader = RequestReader::new();
        let mut start = 0;
        for end in cuts.iter().copied().chain([input.len()]) {
            match reader.feed(&input[start..end]) {
                Ok(Some((used, head))) => {
                    assert!(used <= end - start);
                    return Ok(Some((start + used, head)));
                }
                Ok(None) => start = end,
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    };
    let cuts = cuts(input.len(), sizes);
    let whole = read(&[]);
    assert_eq!(whole, read(&cuts));
    if let Ok(Some((used, head))) = whole {
        assert!(used <= 16 << 10 && input[..used].ends_with(b"\r\n\r\n"));
        let request = head.as_request();
        for options in [ServerOptions::default(), {
            let mut options = ServerOptions::default();
            options.origin = OriginPolicy::SameOrigin(Scheme::Https);
            options.hosts = vec!["a".to_owned(), "[::1]:1".to_owned()];
            options.protocols = vec!["chat".to_owned()];
            options
        }] {
            let answer = options.respond(&request);
            if let Ok(upgrade) = answer {
                let key = request.header("Sec-WebSocket-Key").next().unwrap();
                let accept = accept_key(std::str::from_utf8(key).unwrap());
                let sent = upgrade.headers();
                assert!(sent.contains(&("Sec-WebSocket-Accept", accept)));
                upgradable(input, &request);
            }
        }
    }

    let request = ClientRequest::new("a", "/").protocol("chat").protocol("b");
    let answer = |cuts: &[usize]| {
        let mut client = request.start().unwrap();
        let mut headers = client.headers();
        let key = headers.find(|(name, _)| *name == "Sec-WebSocket-Key");
        let accept = accept_key(key.unwrap().1);
        drop(headers);
        let mut input = input.to_vec();
        if let Some(at) = input.windows(ANSWER.len()).position(|part| part == ANSWER) {
            input[at..at + ANSWER.len()].copy_from_slice(accept.as_bytes());
        }
        let mut start = 0;
        for end in cuts.iter().copied().chain([input.len()]) {
            match client.feed(&input[start..end]) {
                Ok(Some((used, protocol))) => {
                    assert!(matches!(protocol.as_deref(), None | Some("chat" | "b")));
                    return Ok(Some((start + used, protocol)));
                }
                Ok(None) => start = end,
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(None)
    };
    assert_eq!(answer(&[]), answer(&cuts));
}

/// What a proxy in front could read differently must not become a WebSocket.
fn upgradable(input: &[u8], request: &UpgradeRequest<'_>) {
    let mut lines = input.split(|&byte| byte == b'\n');
    let line = lines.find(|line| line != b"\r").unwrap();
    assert!(line.starts_with(b"GET ") && !line.ends_with(b" HTTP/1.0\r"));
    let host = request.header("Host").next().unwrap();
    let host = std::str::from_utf8(host).unwrap().to_ascii_lowercase();
    let target = request.target().to_ascii_lowercase();
    // Any scheme is accepted, but only with this host.
    let own = target.split_once("://").is_some_and(|(_, rest)| {
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        rest[..end] == host
    });
    assert!(target.starts_with('/') || own);
    assert_eq!(request.header("Transfer-Encoding").count(), 0);
    assert!(request.header("Content-Length").all(|size| size == b"0"));
}

/// A name and what to do with raw input.
type Target = (&'static str, fn(&[u8]));

/// The fuzz targets by name. Their stored inputs also run as ordinary tests.
pub const TARGETS: [Target; 3] = [
    ("ws_frames", raw::frames),
    ("ws_encode", raw::sequence),
    ("ws_handshake", raw::handshake),
];

/// Turns the bytes of a fuzzer into arguments.
pub mod raw {
    use super::*;

    /// The first byte holds the role, the limits and the number of split sizes
    /// that follow it. The rest is input.
    pub fn split(data: &[u8]) -> Option<(Role, Limits, &[u8], &[u8])> {
        let (&first, rest) = data.split_first()?;
        let role = match first & 0x40 {
            0 => Role::Client,
            _ => Role::Server,
        };
        let limits = match first & 0x80 {
            0 => tight(),
            _ => Limits::default(),
        };
        let (sizes, bytes) = rest.split_at(usize::from(first & 7).min(rest.len()));
        Some((role, limits, sizes, bytes))
    }

    pub fn frames(data: &[u8]) {
        let Some((role, limits, sizes, bytes)) = split(data) else {
            return;
        };
        super::frames(role, limits, bytes, sizes);

        if let Some((&key, payload)) = data[1..].split_first_chunk::<4>() {
            let mut wire = Vec::new();
            Encoder::new(Role::Client)
                .encode(true, Opcode::Binary, payload, Some(key), &mut wire)
                .unwrap();
            let mut expected = payload.to_vec();
            ritsu_ws::frame::apply_mask(key, 0, &mut expected);
            assert_eq!(&wire[wire.len() - payload.len()..], expected);
        }
    }

    /// Each frame is a byte with its kind, a length and that many bytes.
    pub fn sequence(data: &[u8]) {
        let mut frames = Vec::new();
        let mut rest = data;
        while let [kind, length, tail @ ..] = rest {
            let (payload, next) = tail.split_at(usize::from(*length).min(tail.len()));
            let opcode = OPCODES[usize::from(kind & 0x7f) % OPCODES.len()];
            frames.push((kind & 0x80 != 0, opcode, payload.to_vec()));
            rest = next;
        }
        for role in [Role::Client, Role::Server] {
            super::sequence(role, &frames);
        }
    }

    /// The first byte counts the split sizes that follow it.
    pub fn handshake(data: &[u8]) {
        let Some((&first, rest)) = data.split_first() else {
            return;
        };
        let (sizes, input) = rest.split_at(usize::from(first & 7).min(rest.len()));
        super::handshake(input, sizes);
    }
}
