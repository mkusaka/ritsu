//! ritsu-ws and ritsu-http each have a parser of HTTP/1.1 heads. Two readings of
//! the same bytes are how requests are smuggled, so this gives the same input to
//! both. They must find the same end, the same start line and the same fields, or
//! differ in one of the ways listed in [only_http] and [ACCEPTED_BY_WEBSOCKET].
//! Shared by tests/heads.rs and the fuzz target.
use ritsu_http::proto::{
    ParseError as H, RequestHead, RequestParser, ResponseHead, ResponseParser, Version,
};
use ritsu_ws::handshake::{
    accept_key, ClientHandshake, ClientRequest, HandshakeError, HeadError as W, OriginPolicy,
    RequestReader, ServerOptions,
};

/// Heads of requests that only the reader of ritsu-ws accepts. Except for the
/// sizes, [ServerOptions::respond] must refuse them, so none becomes a WebSocket.
const ACCEPTED_BY_WEBSOCKET: [(&[H], bool, &str); 4] = [
    (
        &[H::StartLineTooLong, H::HeaderTooLong],
        true,
        "ritsu-http limits a line to 8 KiB, ritsu-ws only the whole head to 16",
    ),
    (&[H::InvalidHost], false, "the handshake checks Host"),
    (
        &[H::InvalidTarget],
        false,
        "the handshake checks the target",
    ),
    (
        &[
            H::InvalidContentLength,
            H::ConflictingContentLength,
            H::AmbiguousLength,
            H::InvalidTransferEncoding,
            H::UnsupportedTransferEncoding,
        ],
        false,
        "the handshake refuses every body",
    ),
];

type Head<'a> = (&'a str, &'a str, Vec<(&'a str, &'a [u8])>);

/// Compare what both make of a request.
pub fn request(input: &[u8]) {
    let ws = RequestReader::new().feed(input);
    let http = RequestParser::new(Default::default()).parse(input);
    match (ws, http) {
        (Ok(None), Ok((_, None))) | (Err(_), Err(_)) => (),
        (Ok(Some((used, head))), Ok((other, Some(expected)))) => {
            assert_eq!(used, other, "the heads end at different places");
            let read = head.as_request();
            let fields: Vec<_> = expected.headers.iter().collect();
            let found: Head = (read.method(), read.target(), read.headers().collect());
            let wanted = (expected.method.as_str(), &*expected.target, fields);
            assert_eq!(found, wanted);
            if upgrades(&head) {
                both_upgrade(&expected);
            }
        }
        (Ok(Some((_, head))), Err(error)) => {
            let rule = ACCEPTED_BY_WEBSOCKET.iter();
            let rule = rule.clone().find(|(errors, ..)| errors.contains(&error));
            let (_, may_upgrade, _) = rule.unwrap_or_else(|| panic!("only http refuses: {error}"));
            assert!(*may_upgrade || !upgrades(&head), "upgraded despite {error}");
        }
        (Err(error), Ok((_, Some(_)))) => {
            only_http(error, input, |line| line.ends_with(b" HTTP/1.1\r"))
        }
        // ritsu-ws judges the lines once the head is complete.
        (Ok(None), Err(_)) => (),
        (Err(W::TooLarge), Ok((_, None))) => (),
        (ws, http) => panic!("one finds an end and the other does not: {ws:?} {http:?}"),
    }
}

fn upgrades(head: &ritsu_ws::handshake::RequestHead) -> bool {
    let options = ServerOptions {
        origin: OriginPolicy::Any,
        ..ServerOptions::default()
    };
    options.respond(&head.as_request()).is_ok()
}

/// A WebSocket must begin where ritsu-http sees the end of the request.
fn both_upgrade(head: &RequestHead) {
    assert!(head.offers_upgrade("websocket"));
    assert_eq!(head.framing, ritsu_http::proto::Framing::Length(0));
}

/// The ways in which only ritsu-ws may refuse a head. The connection fails then,
/// so nobody reads what follows the head.
fn only_http(error: W, input: &[u8], current: fn(&[u8]) -> bool) {
    match error {
        // 16 KiB suffice for a WebSocket. Other requests carry larger cookies.
        W::TooLarge => (),
        // ritsu-http skips one empty line, which some clients send after a body.
        // A WebSocket is the first request of its connection.
        _ if input.starts_with(b"\r\n") => (),
        // Only HTTP/1.1 has upgrades.
        W::StartLine => {
            let line = input.split(|&byte| byte == b'\n').next().unwrap();
            assert!(!current(line), "only ritsu-ws refuses this line: {line:?}");
        }
        other => panic!("only ritsu-ws refuses: {other}"),
    }
}

/// Stands for the correct answer to the key of a client. It has the same length.
const ANSWER: &[u8] = b"AAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// Compare what both make of a response to an upgrade request.
pub fn response(input: &[u8]) {
    let request = ClientRequest::new("a", "/").protocol("chat").protocol("b");
    let mut client = request.start().unwrap();
    let key = client
        .headers()
        .find(|(name, _)| *name == "Sec-WebSocket-Key");
    let accept = accept_key(key.unwrap().1);
    let mut input = input.to_vec();
    if let Some(at) = input.windows(ANSWER.len()).position(|part| part == ANSWER) {
        input[at..at + ANSWER.len()].copy_from_slice(accept.as_bytes());
    }
    let ws = client.feed(&input);
    let http = ResponseParser::new(Default::default()).parse(&input);
    match (ws, http) {
        (Ok(None), Ok((_, None))) => (),
        (Ok(Some((used, protocol))), Ok((other, Some(head)))) => {
            assert_eq!(used, other, "the heads end at different places");
            assert_eq!(head.version, Version::Http11);
            assert_eq!(same_check(&client, &head).unwrap(), protocol);
        }
        // Both read the same head, and the handshake refuses it.
        (
            Err(error @ (HandshakeError::Status(_) | HandshakeError::Header(_))),
            Ok((_, Some(head))),
        ) => {
            let other = same_check(&client, &head).unwrap_err();
            assert_eq!(error.to_string(), other.to_string());
        }
        (Err(HandshakeError::Head(error)), Ok((_, Some(_)))) => {
            only_http(error, &input, |line| line.starts_with(b"HTTP/1.1 "));
        }
        (Err(_), Err(H::StartLineTooLong | H::HeaderTooLong)) => (),
        (Ok(Some(_)), Err(H::StartLineTooLong | H::HeaderTooLong)) => (),
        (Err(HandshakeError::Head(_)), Err(_)) | (Ok(None), Err(_)) => (),
        (Err(HandshakeError::Head(W::TooLarge)), Ok((_, None))) => (),
        (ws, http) => panic!("different readings: {ws:?} {http:?}"),
    }
}

fn same_check(
    client: &ClientHandshake,
    head: &ResponseHead,
) -> Result<Option<String>, HandshakeError> {
    client.check(head.status.code(), head.headers.iter())
}

/// The input as it is, and completed, since ritsu-ws judges only complete heads.
pub fn both(input: &[u8]) {
    for compare in [request, response] {
        compare(input);
        compare(&[input, b"\r\n\r\n"].concat());
        compare(&[input, b"\n\r\n"].concat());
    }
}
