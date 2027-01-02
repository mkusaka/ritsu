use super::{status_line, version};
use crate::{
    encode_interim,
    framing::{line_byte, LineStep},
    outgoing, BodyLength, Headers, ParseError, Status, Version,
};
use alloc::vec::Vec;

fn check_start_line(raw: &[u8]) {
    // The exact scanner state for an arbitrary prefix advances to the exact
    // next state. The empty prefix is the base, so splits preserve the state.
    let cut = kani::any_where(|n: &u8| usize::from(*n) < raw.len()) as usize;
    let text = raw.len() - 2;
    let mut bytes = Vec::with_capacity(24);
    bytes.extend_from_slice(&raw[..text]);
    bytes.truncate(cut.min(text));
    let mut cr = cut == text + 1;
    let expected = if cr {
        LineStep::Complete
    } else {
        LineStep::More
    };
    assert_eq!(line_byte(&mut bytes, &mut cr, raw[cut], 24), expected);
    assert_eq!(cr, cut == text, "HTTP/1 split preserves pending CR");
    assert_eq!(bytes.len(), (cut + 1).min(text));
    let i = kani::any_where(|n: &u8| usize::from(*n) <= bytes.len()) as usize;
    if i < bytes.len() {
        assert_eq!(bytes[i], raw[i]);
    }
}

fn get_wire(octet: u8) -> [u8; 19] {
    let mut raw = *b"GET /a HTTP/1.1\r\n\r\n";
    raw[5] = octet;
    raw
}

#[kani::proof]
#[kani::unwind(23)]
fn http1_head() {
    // GET with a symbolic target octet, below the separate Host policy.
    let octet = kani::any_where(|b: &u8| b.is_ascii_lowercase());
    let raw = get_wire(octet);
    let mut wire = Vec::with_capacity(32);
    outgoing::write_request(
        &mut wire,
        b"GET",
        &[b'/', octet],
        Headers::new().raw(),
        BodyLength::None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(wire.len(), raw.len(), "HTTP/1 request round trip");
    let i = kani::any_where(|n: &u8| usize::from(*n) < raw.len()) as usize;
    assert_eq!(wire[i], raw[i], "HTTP/1 request round trip");
}

#[kani::proof]
#[kani::unwind(19)]
fn http1_request_split() {
    let octet = kani::any_where(|b: &u8| b.is_ascii_lowercase());
    check_start_line(&get_wire(octet)[..17]);
}

#[kani::proof]
#[kani::unwind(10)]
fn http1_request_version() {
    // The complete request grammar timed out, even on fixed GET inputs.
    // Check the shared version boundary with every three-octet suffix.
    let [major, dot, minor]: [u8; 3] = kani::any();
    let raw = [b'H', b'T', b'T', b'P', b'/', major, dot, minor];
    let expected = if dot != b'.' || !major.is_ascii_digit() || !minor.is_ascii_digit() {
        None
    } else if major != b'1' {
        Some(Err(ParseError::UnsupportedVersion))
    } else if minor == b'0' {
        Some(Ok(Version::Http10))
    } else {
        Some(Ok(Version::Http11))
    };
    assert_eq!(version(&raw), expected, "HTTP/1 request version from wire");
}

#[kani::proof]
#[kani::unwind(19)]
fn http1_response_head() {
    // Two informational status codes without a mapped reason or fields.
    let (status, raw) = if kani::any::<bool>() {
        (Status::from_static(102), b"HTTP/1.1 102 \r\n\r\n")
    } else {
        (Status::from_static(199), b"HTTP/1.1 199 \r\n\r\n")
    };
    let mut wire = Vec::with_capacity(raw.len());
    encode_interim(&mut wire, status);
    assert_eq!(wire.len(), raw.len(), "HTTP/1 response status round trip");
    let i = kani::any_where(|n: &u8| usize::from(*n) < raw.len()) as usize;
    assert_eq!(wire[i], raw[i], "HTTP/1 response status round trip");
    check_start_line(&raw[..raw.len() - 2]);
    assert_eq!(
        status_line(&raw[..raw.len() - 4]),
        Ok((Version::Http11, status))
    );
}
