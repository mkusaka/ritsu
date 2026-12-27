//! Message encoding. Names, values, methods and targets are validated, so
//! application data cannot add a line or change the framing.
use super::{
    date::write_date, message::valid_target, parse::valid_host, Headers, InvalidHeader, Method,
    Status,
};

use super::framing::{write_chunk, write_length, write_terminator, BodyLength};

/// Fields derived from the connection state. Applications cannot set them.
pub(crate) fn is_managed(name: &[u8]) -> bool {
    [
        "connection",
        "content-length",
        "keep-alive",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ]
    .iter()
    .any(|managed| name.eq_ignore_ascii_case(managed.as_bytes()))
}

/// Fields that lose their meaning or become dangerous after the body.
pub(super) fn is_forbidden_trailer(name: &[u8]) -> bool {
    is_managed(name)
        || [
            "authorization",
            "cache-control",
            "content-encoding",
            "content-range",
            "content-type",
            "cookie",
            "expect",
            "host",
            "location",
            "proxy-authorization",
            "range",
            "set-cookie",
        ]
        .iter()
        .any(|other| name.eq_ignore_ascii_case(other.as_bytes()))
}

fn fields(out: &mut Vec<u8>, headers: &Headers) {
    for (name, value) in headers.raw() {
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(b"\r\n");
    }
}

/// The reused output buffer receives each part directly. Checks before writing
/// anything.
fn write_head(
    out: &mut Vec<u8>,
    start: [&[u8]; 5],
    dated: bool,
    headers: &Headers,
    length: BodyLength,
    connection: Option<&'static str>,
) -> Result<(), InvalidHeader> {
    let switching = connection == Some("Upgrade");
    let allowed =
        |name: &[u8]| !is_managed(name) || (switching && name.eq_ignore_ascii_case(b"upgrade"));
    if !headers.raw().all(|(name, _)| allowed(name)) {
        return Err(InvalidHeader::Name);
    }
    if connection.is_some_and(|value| !value.bytes().all(super::framing::is_text)) {
        return Err(InvalidHeader::Value);
    }
    for part in start {
        out.extend_from_slice(part);
    }
    fields(out, headers);
    if dated && !headers.contains("date") {
        out.extend_from_slice(b"Date: ");
        write_date(out);
        out.extend_from_slice(b"\r\n");
    }
    if let Some(value) = connection {
        out.extend_from_slice(b"Connection: ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    write_length(out, length);
    Ok(())
}

/// Append a response head. Connection and framing fields come only from the
/// arguments. A header list containing one is rejected, leaving the output
/// unchanged. Upgrade is allowed only if the connection field is `Upgrade`.
pub fn encode_response(
    out: &mut Vec<u8>,
    status: Status,
    headers: &Headers,
    length: BodyLength,
    connection: Option<&'static str>,
) -> Result<(), InvalidHeader> {
    let digits = status.digits();
    let start = status_line(status, &digits);
    write_head(out, start, false, headers, length, connection)
}

/// As [encode_response], with the current Date unless the list has one. Each
/// thread formats a second once.
pub fn encode_dated_response(
    out: &mut Vec<u8>,
    status: Status,
    headers: &Headers,
    length: BodyLength,
    connection: Option<&'static str>,
) -> Result<(), InvalidHeader> {
    let digits = status.digits();
    let start = status_line(status, &digits);
    write_head(out, start, true, headers, length, connection)
}

fn status_line(status: Status, digits: &[u8; 3]) -> [&[u8]; 5] {
    let reason = status.reason().as_bytes();
    [b"HTTP/1.1 ", digits, b" ", reason, b"\r\n"]
}

/// Append an informational response without header fields.
pub fn encode_interim(out: &mut Vec<u8>, status: Status) {
    debug_assert!(status.is_informational());
    for part in status_line(status, &status.digits()) {
        out.extend_from_slice(part);
    }
    out.extend_from_slice(b"\r\n");
}

/// Append a request head. In addition to the rules of [encode_response],
/// requires exactly one valid Host field and a target allowed for the
/// method. An invalid target is reported as an invalid value.
pub fn encode_request(
    out: &mut Vec<u8>,
    method: &Method,
    target: &str,
    headers: &Headers,
    length: BodyLength,
    connection: Option<&'static str>,
) -> Result<(), InvalidHeader> {
    let mut hosts = headers.get_all("host");
    let host = matches!((hosts.next(), hosts.next()), (Some(host), None) if valid_host(host));
    if !host || !valid_target(method, target) {
        return Err(InvalidHeader::Value);
    }
    let method = method.as_str().as_bytes();
    let start = [method, b" ", target.as_bytes(), b" HTTP/1.1", b"\r\n"];
    write_head(out, start, false, headers, length, connection)
}

/// Append one chunk. Empty data is ignored, since an empty chunk would end
/// the body.
pub fn encode_chunk(out: &mut Vec<u8>, data: &[u8]) {
    write_chunk(out, data);
}

/// Append the end of a chunked body. Fields unsuitable for a trailer are
/// rejected, leaving the output unchanged.
pub fn encode_last_chunk(out: &mut Vec<u8>, trailers: &Headers) -> Result<(), InvalidHeader> {
    if trailers.is_empty() {
        write_terminator(out);
        return Ok(());
    }
    if trailers.raw().any(|(name, _)| is_forbidden_trailer(name)) {
        return Err(InvalidHeader::Name);
    }
    out.extend_from_slice(b"0\r\n");
    fields(out, trailers);
    out.extend_from_slice(b"\r\n");
    Ok(())
}
