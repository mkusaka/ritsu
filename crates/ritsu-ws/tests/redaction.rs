//! Debug output of a handshake must not contain credentials.
mod common;
use common::{pipe, WIDE};
use ritsu_ws::{
    frame::{Decoder, Limits, Role},
    handshake::{ClientRequest, RequestReader, ServerOptions},
    Config, WebSocket,
};
use std::fmt::Debug;

const SECRET: &str = "hunter2";

/// Fail if the secret is shown as text or as a list of numbers.
#[track_caller]
fn hides(value: &dyn Debug) -> String {
    let numbers = format!("{:?}", SECRET.as_bytes());
    let numbers = numbers.trim_matches(['[', ']']);
    for text in [format!("{value:?}"), format!("{value:#?}")] {
        let joined: String = text.split_whitespace().collect();
        assert!(!text.contains(SECRET), "{text}");
        assert!(!joined.contains(&numbers.replace(' ', "")), "{text}");
    }
    format!("{value:?}")
}

#[test]
fn client_requests_hide_credentials() {
    let request = ClientRequest::new("example.com", format!("/chat?token={SECRET}"))
        .origin("https://example.com")
        .protocol("chat")
        .protocol(SECRET)
        .header("Authorization", format!("Bearer {SECRET}"))
        .header("X-Anything", SECRET)
        .header("X-Plain", "visible")
        .mark_sensitive("x-anything");
    let mut handshake = request.start().unwrap();
    handshake
        .feed(format!("HTTP/1.1 401 No\r\nSet-Cookie: {SECRET}").as_bytes())
        .unwrap();
    for text in [hides(&request), hides(&handshake)] {
        assert!(text.contains("/chat?<redacted>"), "{text}");
        assert!(text.contains("X-Anything"), "{text}");
        assert!(text.contains("https://example.com"), "{text}");
        assert!(text.contains("visible"), "{text}");
    }
    let sent = std::str::from_utf8(handshake.request()).unwrap();
    assert_eq!(sent.matches(SECRET).count(), 4);
}

#[test]
fn server_heads_hide_credentials() {
    let input = format!(
        "GET /chat?token={SECRET} HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\n\
         Cookie: {SECRET}\r\nSec-WebSocket-Protocol: chat, {SECRET}\r\nX-Plain: visible\r\n\r\n"
    );
    let mut reader = RequestReader::new();
    reader.feed(&input.as_bytes()[..60]).unwrap();
    hides(&reader);
    let (_, head) = reader.feed(&input.as_bytes()[60..]).unwrap().unwrap();
    hides(&reader);
    for text in [hides(&head), hides(&head.as_request())] {
        assert!(text.contains("/chat?<redacted>"), "{text}");
        assert!(
            text.contains("websocket") && text.contains("visible"),
            "{text}"
        );
    }
}

/// A browser cannot send other headers, so some programs put a token here.
#[test]
fn a_negotiated_subprotocol_is_hidden() {
    let handshake = ClientRequest::new("a", "/").protocol(SECRET);
    let mut handshake = handshake.start().unwrap();
    let mut options = ServerOptions::default();
    options.protocols = vec![SECRET.into()];
    let mut reader = RequestReader::new();
    let (_, head) = reader.feed(handshake.request()).unwrap().unwrap();
    let upgrade = options.respond(&head.as_request()).unwrap();
    assert_eq!(upgrade.protocol(), Some(SECRET));
    hides(&upgrade);
    // The answer repeats the name.
    let answer = upgrade.to_bytes();
    handshake.feed(&answer[..answer.len() - 1]).unwrap();
    hides(&handshake);
    let (_, protocol) = handshake.feed(b"\n").unwrap().unwrap();
    hides(&handshake);
    let socket = WebSocket::new(pipe(WIDE).0, Role::Client, Config::default(), vec![]);
    let socket = socket.unwrap().with_protocol(protocol);
    assert_eq!(socket.protocol(), Some(SECRET));
    hides(&socket);
}

#[test]
fn decoders_hide_unfinished_messages() {
    for opcode in [1, 2, 9] {
        let mut frame = vec![0x80 | opcode, 8];
        frame.extend_from_slice(SECRET.as_bytes());
        let mut decoder = Decoder::new(Role::Client, Limits::default());
        assert_eq!(decoder.decode(&mut frame), Ok((9, None)));
        hides(&decoder);
    }
}
