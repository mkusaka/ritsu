use super::{request_line, status_line};
use crate::{
    encode_request, encode_response,
    framing::{head_line, LineStep},
    BodyLength, Headers, Method, Status, Version,
};

fn start_line(wire: &[u8]) -> (usize, Vec<u8>) {
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let (mut bytes, mut cr, mut read) = (Vec::with_capacity(32), false, 0);
    let (used, step) = head_line(&mut bytes, &mut cr, &wire[..cut], 32, &mut read, 64).unwrap();
    if step != LineStep::Complete {
        assert_eq!((used, step), (cut, LineStep::More));
        let (_, step) = head_line(&mut bytes, &mut cr, &wire[cut..], 32, &mut read, 64).unwrap();
        assert_eq!(step, LineStep::Complete);
    }
    (read, bytes)
}

#[kani::proof]
#[kani::unwind(23)]
fn http1_head() {
    // One GET head with a symbolic target and a Host field. Check the real
    // head scanner and start-line grammar at every cut, not host resolution.
    let path = if kani::any::<bool>() { "/a" } else { "/b" };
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
    wire.push(b'!');
    let (used, line) = start_line(&wire);
    let (method, target, version) = request_line(&line).unwrap();
    assert!(
        method == Method::Get && target == path && version == Version::Http11,
        "HTTP/1 request round trip"
    );
    assert_eq!(&wire[used..], b"host: a\r\n\r\n!");
}

#[kani::proof]
#[kani::unwind(29)]
fn http1_response_head() {
    // Two status codes with differently sized reason phrases, no fields,
    // and every cut including cuts past the end of the status line.
    let status = Status::new(if kani::any::<bool>() { 200 } else { 204 }).unwrap();
    let mut wire = Vec::with_capacity(32);
    encode_response(&mut wire, status, &Headers::new(), BodyLength::None, None).unwrap();
    wire.push(b'!');
    let (used, line) = start_line(&wire);
    assert_eq!(
        status_line(&line),
        Ok((Version::Http11, status)),
        "HTTP/1 response status round trip"
    );
    assert_eq!(&wire[used..], b"\r\n!");
}
