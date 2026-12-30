use super::{request_line, status_line};
use crate::{
    encode_request, encode_response,
    framing::{line_byte, LineStep},
    BodyLength, Headers, Method, Status, Version,
};

fn check_start_line(raw: &[u8]) {
    // The input is just the start line with CRLF. Any split after its CRLF
    // produces the same start line and belongs to the caller's next read.
    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let (mut bytes, mut cr, mut read) = (Vec::with_capacity(24), false, 0);
    for piece in [&raw[..cut], &raw[cut..]] {
        for &byte in piece {
            read += 1;
            let expected = if read == raw.len() {
                LineStep::Complete
            } else {
                LineStep::More
            };
            assert_eq!(line_byte(&mut bytes, &mut cr, byte, 24), expected);
        }
    }
    assert_eq!(read, raw.len());
    assert_eq!(bytes.len() + 2, raw.len());
    let i = kani::any_where(|n: &usize| *n < bytes.len());
    assert_eq!(bytes[i], raw[i]);
}

#[kani::proof]
#[kani::unwind(23)]
fn http1_head() {
    // Symbolic target in a bodyless GET. Compare both directions with the
    // wire shape, including the Host field and the terminating blank line.
    let (path, raw) = if kani::any::<bool>() {
        ("/a", b"GET /a HTTP/1.1\r\nhost: a\r\n\r\n")
    } else {
        ("/b", b"GET /b HTTP/1.1\r\nhost: a\r\n\r\n")
    };
    let mut headers = Headers::new();
    headers.append("host", b"a").unwrap();
    let mut wire = Vec::with_capacity(32);
    encode_request(
        &mut wire,
        &Method::Get,
        path,
        &headers,
        BodyLength::None,
        None,
    )
    .unwrap();
    assert_eq!(wire.len(), raw.len(), "HTTP/1 request round trip");
    let i = kani::any_where(|n: &usize| *n < raw.len());
    assert_eq!(wire[i], raw[i], "HTTP/1 request round trip");
    check_start_line(&raw[..17]);
    let (method, target, version) = request_line(&raw[..15]).unwrap();
    assert!(method == Method::Get && target == path && version == Version::Http11);
}

#[kani::proof]
#[kani::unwind(29)]
fn http1_response_head() {
    // Two status codes and their different reason phrases, without fields.
    let (code, raw): (u16, &[u8]) = if kani::any::<bool>() {
        (200, b"HTTP/1.1 200 OK\r\n\r\n")
    } else {
        (204, b"HTTP/1.1 204 No Content\r\n\r\n")
    };
    let status = Status::new(code).unwrap();
    let mut wire = Vec::with_capacity(32);
    encode_response(&mut wire, status, &Headers::new(), BodyLength::None, None).unwrap();
    assert_eq!(wire.len(), raw.len());
    let i = kani::any_where(|n: &usize| *n < raw.len());
    assert_eq!(wire[i], raw[i], "HTTP/1 response status round trip");
    check_start_line(&raw[..raw.len() - 2]);
    assert_eq!(
        status_line(&raw[..raw.len() - 4]),
        Ok((Version::Http11, status))
    );
}
