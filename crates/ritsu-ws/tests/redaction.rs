//! Debug output of a handshake must not contain credentials.
use ritsu_ws::{
    frame::{Decoder, Limits, Role},
    handshake::{ClientRequest, RequestReader},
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
    assert_eq!(sent.matches(SECRET).count(), 3);
}

#[test]
fn server_heads_hide_credentials() {
    let input = format!(
        "GET /chat?token={SECRET} HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\n\
         Cookie: {SECRET}\r\nX-Plain: visible\r\n\r\n"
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
