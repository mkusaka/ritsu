//! Message encoding. Names, values, methods and targets are validated, so
//! application data cannot add a line or change the framing.
#[cfg(feature = "std")]
use super::date::write_date;
use super::{message::valid_target, parse::valid_host, Headers, InvalidHeader, Method, Status};
use alloc::vec::Vec;

use super::framing::{write_chunk, write_terminator, BodyLength};
pub(super) use super::outgoing::is_forbidden_trailer;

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
    #[cfg(feature = "std")]
    let date = (dated && (headers.is_empty() || !headers.contains("date"))).then_some(write_date);
    #[cfg(not(feature = "std"))]
    let date = {
        debug_assert!(!dated);
        None::<fn(&mut Vec<u8>)>
    };
    super::outgoing::write_head(
        out,
        start,
        headers.raw(),
        length,
        connection.map(str::as_bytes),
        connection == Some("Upgrade"),
        date,
    )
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
#[cfg(feature = "std")]
pub fn encode_dated_response(
    out: &mut Vec<u8>,
    status: Status,
    headers: &Headers,
    length: BodyLength,
    connection: Option<&'static str>,
) -> Result<(), InvalidHeader> {
    let digits;
    let start = if status == Status::OK {
        [b"HTTP/1.1 200 OK\r\n" as &[u8], b"", b"", b"", b""]
    } else {
        digits = status.digits();
        status_line(status, &digits)
    };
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
    super::outgoing::write_request(
        out,
        method.as_str().as_bytes(),
        target.as_bytes(),
        headers.raw(),
        length,
        connection.map(str::as_bytes),
        connection == Some("Upgrade"),
    )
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
    super::outgoing::fields(out, trailers.raw());
    out.extend_from_slice(b"\r\n");
    Ok(())
}
