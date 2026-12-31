//! What this parser accepts means the same to httparse, which hyper uses. A
//! difference in where a message ends or what it says would let a request pass
//! one of two servers in a row unseen. Shared by a test and /fuzz.
//!
//! httparse is laxer in many places, so it may accept what is refused here.
use httparse::{parse_chunk_size, parse_headers, Status::Complete, EMPTY_HEADER};
use ritsu_http_proto::*;

const FIELDS: usize = 200;

fn assert_fields(ours: &Headers, theirs: &[httparse::Header]) {
    assert_eq!(ours.len(), theirs.len());
    for ((name, value), other) in ours.iter().zip(theirs) {
        assert!(name.eq_ignore_ascii_case(other.name), "{name} {other:?}");
        assert_eq!(value, other.value, "{name}");
    }
}

/// A later minor version is read as HTTP/1.1, as RFC 9110 section 2.5 asks.
/// httparse refuses it, so it gets the version that is meant.
fn known_version(input: &[u8], ends_line: bool) -> Vec<u8> {
    let mut input = input.to_vec();
    let start = input.iter().take_while(|b| b"\r\n".contains(b)).count();
    let line = &mut input[start..];
    let end = if ends_line {
        line.iter().position(|&b| b == b'\r').unwrap_or(line.len())
    } else {
        line.len().min(8)
    };
    if let [.., b'H', b'T', b'T', b'P', b'/', b'1', b'.', minor @ b'2'..=b'9'] = &mut line[..end] {
        *minor = b'1';
    }
    input
}

fn minor(version: Version) -> Option<u8> {
    Some(u8::from(version == Version::Http11))
}

fn request(input: &[u8]) -> &'static str {
    let Ok((used, head)) = RequestParser::new(Limits::default()).parse(input) else {
        return "refused";
    };
    let input = known_version(input, true);
    let mut fields = [EMPTY_HEADER; FIELDS];
    let mut other = httparse::Request::new(&mut fields);
    let result = other.parse(&input);
    let Some(head) = head else {
        assert!(!matches!(result, Ok(Complete(_))), "{other:?}");
        return "partial";
    };
    assert_eq!(result, Ok(Complete(used)));
    assert_eq!(Some(head.method.as_str()), other.method);
    assert_eq!(Some(&head.target[..]), other.path);
    assert_eq!(minor(head.version), other.version);
    assert_fields(&head.headers, other.headers);
    "request"
}

fn response(input: &[u8]) -> &'static str {
    let Ok((used, head)) = ResponseParser::new(Limits::default()).parse(input) else {
        return "refused";
    };
    let input = known_version(input, false);
    let mut fields = [EMPTY_HEADER; FIELDS];
    let mut other = httparse::Response::new(&mut fields);
    let result = other.parse(&input);
    let Some(head) = head else {
        assert!(!matches!(result, Ok(Complete(_))), "{other:?}");
        return "partial";
    };
    assert_eq!(result, Ok(Complete(used)));
    assert_eq!(Some(head.status.code()), other.code);
    assert_eq!(minor(head.version), other.version);
    assert_fields(&head.headers, other.headers);
    "response"
}

fn chunked(input: &[u8]) -> &'static str {
    let mut decoder = BodyDecoder::new(Framing::Chunked, Limits::default());
    let (mut rest, mut body) = (input, Vec::new());
    let ended = loop {
        let Ok((used, event)) = decoder.decode(rest, usize::MAX) else {
            return "refused";
        };
        rest = &rest[used..];
        match event {
            BodyEvent::Data(data) => body.extend_from_slice(data),
            BodyEvent::NeedInput => break false,
            BodyEvent::End => break true,
        }
    };
    // The same bytes, chunk by chunk.
    let (mut other, mut sent) = (input, Vec::new());
    loop {
        // httparse takes at most 16 digits. RFC 9112 section 7.1 sets no limit
        // to leading zeros.
        while let [b'0', digit, ..] = other {
            if !digit.is_ascii_hexdigit() {
                break;
            }
            other = &other[1..];
        }
        let Ok(Complete((used, size))) = parse_chunk_size(other) else {
            assert!(!ended, "no chunk at {other:?}");
            break;
        };
        other = &other[used..];
        if size == 0 {
            break;
        }
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        sent.extend_from_slice(&other[..size.min(other.len())]);
        let Some(next) = other.get(size..).and_then(|end| end.strip_prefix(b"\r\n")) else {
            assert!(!ended, "no end of a chunk of {size}");
            break;
        };
        other = next;
    }
    assert_eq!(body, sent);
    if !ended {
        return "partial body";
    }
    let mut fields = [EMPTY_HEADER; FIELDS];
    let Ok(Complete((used, fields))) = parse_headers(other, &mut fields) else {
        panic!("no trailers in {other:?}");
    };
    assert_eq!(&other[used..], rest);
    match decoder.trailers() {
        Some(trailers) => assert_fields(trailers, fields),
        None => assert!(fields.is_empty()),
    }
    "body"
}

/// The first byte chooses the kind of the message in the rest.
pub fn exercise(data: &[u8]) -> &'static str {
    let Some((first, input)) = data.split_first() else {
        return "refused";
    };
    match first % 3 {
        0 => request(input),
        1 => response(input),
        _ => chunked(input),
    }
}
