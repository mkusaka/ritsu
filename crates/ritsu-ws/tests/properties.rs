//! Generated input for the properties that the fuzz targets check too.
//!
//! PROPTEST_CASES sets the number of cases. A failing case is shrunk and stored
//! in properties.regressions, which runs first and belongs into the repository.
#[path = "common/properties.rs"]
mod properties;

use properties::{frames, handshake, sequence, tight, OPCODES};
use proptest::{
    collection::vec,
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, FileFailurePersistence},
};
use ritsu_ws::frame::{Encoder, Limits, Opcode, Role};

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_frame = 70_000;
    limits.max_message = 100_000;
    limits
}

fn config() -> Config {
    Config {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..Config::default()
    }
}

fn role() -> impl Strategy<Value = Role> {
    select(vec![Role::Client, Role::Server])
}

fn sizes() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![vec(0..4u8, 0..4), vec(0..=255u8, 0..4)]
}

/// Characters of every encoded length.
fn text() -> impl Strategy<Value = Vec<u8>> {
    let any = select(vec![
        'a',
        '\0',
        '\u{7f}',
        '\u{e9}',
        '\u{800}',
        '\u{20ac}',
        '\u{1f600}',
    ]);
    vec(any, 0..60).prop_map(|text| text.into_iter().collect::<String>().into_bytes())
}

#[derive(Debug, Clone)]
struct Message {
    opcode: Opcode,
    payload: Vec<u8>,
    /// Where to split it, with a control frame at each place.
    cuts: Vec<Index>,
    control: (Opcode, Vec<u8>),
}

fn message() -> impl Strategy<Value = Message> {
    let bytes = prop_oneof![
        12 => vec(any::<u8>(), 0..300),
        // Lengths that need 64 bits.
        1 => (65_530..66_000usize).prop_map(|size| vec![7; size]),
    ];
    let content = prop_oneof![
        text().prop_map(|data| (Opcode::Text, data)),
        bytes.prop_map(|data| (Opcode::Binary, data)),
    ];
    let control = (
        select(vec![Opcode::Ping, Opcode::Pong]),
        vec(any::<u8>(), 0..=125),
    );
    (content, vec(any::<Index>(), 0..4), control).prop_map(|((opcode, payload), cuts, control)| {
        Message {
            opcode,
            payload,
            cuts,
            control,
        }
    })
}

fn encode(peer: Role, messages: &[Message], close: Option<&[u8]>, key: [u8; 4]) -> Vec<u8> {
    let key = (peer == Role::Client).then_some(key);
    let mut encoder = Encoder::new(peer);
    let mut out = Vec::new();
    for message in messages {
        let size = message.payload.len() + 1;
        let mut cuts: Vec<_> = message.cuts.iter().map(|cut| cut.index(size)).collect();
        cuts.sort_unstable();
        let (mut start, mut opcode) = (0, message.opcode);
        for end in cuts {
            let part = &message.payload[start..end];
            encoder.encode(false, opcode, part, key, &mut out).unwrap();
            let (kind, payload) = &message.control;
            encoder.encode(true, *kind, payload, key, &mut out).unwrap();
            (start, opcode) = (end, Opcode::Continuation);
        }
        let part = &message.payload[start..];
        encoder.encode(true, opcode, part, key, &mut out).unwrap();
    }
    if let Some(status) = close {
        encoder
            .encode(true, Opcode::Close, status, key, &mut out)
            .unwrap();
    }
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn messages_arrive_as_sent(
        role in role(),
        messages in vec(message(), 0..5),
        close in proptest::option::of(select(vec![&b""[..], b"\x03\xe8", b"\x0f\xa0bye"])),
        key in any::<[u8; 4]>(),
        sizes in sizes(),
    ) {
        let peer = if role == Role::Client { Role::Server } else { Role::Client };
        let bytes = encode(peer, &messages, close, key);
        let (events, error, idle) = frames(role, limits(), &bytes, &sizes);
        prop_assert_eq!((error, idle), (None, true));
        let controls: usize = messages.iter().map(|message| message.cuts.len()).sum();
        prop_assert_eq!(events.len(), messages.len() + controls + usize::from(close.is_some()));
    }

    #[test]
    fn damaged_streams_agree_with_the_reference(
        role in role(),
        limits in select(vec![limits(), tight()]),
        messages in vec(message(), 0..4),
        key in any::<[u8; 4]>(),
        flips in vec((any::<Index>(), 0..8u8), 0..4),
        length in any::<Index>(),
        whole in any::<bool>(),
        sizes in sizes(),
    ) {
        let peer = if role == Role::Client { Role::Server } else { Role::Client };
        let mut bytes = encode(peer, &messages, None, key);
        for (at, bit) in flips {
            if !bytes.is_empty() {
                let at = at.index(bytes.len());
                bytes[at] ^= 1 << bit;
            }
        }
        if !whole {
            bytes.truncate(length.index(bytes.len() + 1));
        }
        frames(role, limits, &bytes, &sizes);
    }

    #[test]
    fn noise_agrees_with_the_reference(
        role in role(),
        bytes in vec(prop_oneof![any::<u8>(), select(vec![0, 1, 0x80, 0x81, 0x82, 0x88])], 0..50),
        sizes in sizes(),
    ) {
        frames(role, tight(), &bytes, &sizes);
    }

    #[test]
    fn the_encoder_stays_within_the_protocol(
        role in role(),
        frames in vec((any::<bool>(), select(OPCODES.to_vec()), vec(any::<u8>(), 0..130)), 0..9),
    ) {
        sequence(role, &frames);
    }

    #[test]
    fn handshakes_have_one_meaning(
        start in "(\r\n)?(GET /[a-z?]{0,3} HTTP/1\\.1|GET (\\*|a|a:1|http://a/b|[a-z]{1,4}://a|//a/b|/a#b)[a-z/?:]{0,3} HTTP/1\\.[0-2]|HTTP/1\\.1 101( [a-z]{0,3})?|[ -~]{0,20})\r\n",
        fields in vec(prop_oneof![
            Just("Host: a\r\n".to_owned()),
            Just("Upgrade: websocket\r\n".to_owned()),
            Just("Connection: keep-alive, Upgrade\r\n".to_owned()),
            Just("Sec-WebSocket-Version: 13\r\n".to_owned()),
            Just("Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n".to_owned()),
            Just("Sec-WebSocket-Accept: AAAAAAAAAAAAAAAAAAAAAAAAAAA=\r\n".to_owned()),
            "Sec-WebSocket-Protocol: (chat|b|x)(, ?(chat|b|x))?\r\n",
            "Host: (a|b|a:80:80|\\[::1\\]|\\[x\\])?\r\n",
            "Content-Length ?:( ?[+]?[05]{0,2}|0, 0)\r\n",
            "Transfer-Encoding: ?(chunked|identity)?\r\n",
            "[ \t]folded\r\n",
            "A: b(\r|\n|\r\r\n)",
            "[!-~]{0,5}:[ -~\t]{0,9}\r\n",
        ], 0..9),
        end in "(\r\n)?[ -~]{0,3}",
        sizes in sizes(),
    ) {
        handshake((start + &fields.concat() + &end).as_bytes(), &sizes);
    }
}
