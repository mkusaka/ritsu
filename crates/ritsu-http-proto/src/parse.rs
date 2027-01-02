//! Incremental message heads and the framing rules of RFC 9112 section 6.
use super::{framing::is_text, Status, Version};
#[cfg(any(feature = "alloc", verus_only))]
use super::{
    message::{split_absolute, valid_target},
    scan::Head,
    Headers, Method, RequestHead, ResponseHead,
};
#[cfg(feature = "alloc")]
use alloc::{borrow::ToOwned, string::String};
use core::{fmt, net::Ipv6Addr};
#[cfg(all(kani, feature = "alloc"))]
#[path = "kani_head.rs"]
mod kani_head;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Bounds on everything a peer can make a parser retain or skip. A line
/// excludes its CRLF. Totals include every byte on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(verus_only, verus_verify)]
pub struct Limits {
    /// Longest request or status line.
    pub start_line: usize,
    /// Longest header or trailer line.
    pub header_line: usize,
    /// Most header fields. Trailers are counted separately.
    pub headers: usize,
    /// Total size of a head, including any skipped empty line.
    pub head_bytes: usize,
    /// Total size of a trailer section.
    pub trailer_bytes: usize,
    /// Longest chunk size line, including its extensions.
    pub chunk_line: usize,
    /// Total size of chunk extensions in one body.
    pub chunk_extension_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            start_line: 8 * 1024,
            header_line: 8 * 1024,
            headers: 100,
            head_bytes: 64 * 1024,
            trailer_bytes: 8 * 1024,
            chunk_line: 256,
            chunk_extension_bytes: 4 * 1024,
        }
    }
}

/// A rejected message. The byte stream has no trustworthy boundary after
/// one of these, so the connection must not be reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(verus_only, verus_verify)]
pub enum ParseError {
    /// CR without a following LF.
    BareCr,
    /// LF without a preceding CR.
    BareLf,
    /// The request or status line exceeds its limit.
    StartLineTooLong,
    /// A header or trailer line exceeds its limit.
    HeaderTooLong,
    /// Too many header or trailer fields.
    TooManyHeaders,
    /// The whole head exceeds its limit.
    HeadTooLarge,
    /// The whole trailer section exceeds its limit.
    TrailersTooLarge,
    /// Malformed request line.
    InvalidRequestLine,
    /// The target has no valid form for this method.
    InvalidTarget,
    /// Malformed status line.
    InvalidStatusLine,
    /// A well-formed version other than HTTP/1.x.
    UnsupportedVersion,
    /// The field name is not a token.
    InvalidHeaderName,
    /// Whitespace between a field name and its colon.
    WhitespaceBeforeColon,
    /// A line starting with whitespace.
    ObsoleteFold,
    /// A control byte in a field value.
    InvalidHeaderValue,
    /// Missing, repeated, malformed or contradictory Host.
    InvalidHost,
    /// Content-Length is not a decimal number below 2^64.
    InvalidContentLength,
    /// Content-Length values differ.
    ConflictingContentLength,
    /// Both Content-Length and Transfer-Encoding are present.
    AmbiguousLength,
    /// Transfer-Encoding does not end in one plain chunked coding, or the
    /// message is HTTP/1.0.
    InvalidTransferEncoding,
    /// A coding other than chunked.
    UnsupportedTransferEncoding,
    /// The chunk size is not hexadecimal or exceeds 64 bits.
    InvalidChunkSize,
    /// Malformed chunk extension.
    InvalidChunkExtension,
    /// Chunk extensions exceed the limit for a line or for the body.
    ChunkExtensionTooLong,
    /// Chunk data is not followed by CRLF.
    InvalidChunkEnd,
    /// A trailer that could change framing, routing or authentication.
    ForbiddenTrailer,
}

impl ParseError {
    /// The response a server should give before closing.
    pub fn status(self) -> Status {
        match self {
            Self::StartLineTooLong => Status::URI_TOO_LONG,
            Self::HeaderTooLong
            | Self::TooManyHeaders
            | Self::HeadTooLarge
            | Self::TrailersTooLarge => Status::HEADER_FIELDS_TOO_LARGE,
            Self::UnsupportedTransferEncoding => Status::NOT_IMPLEMENTED,
            Self::UnsupportedVersion => Status::VERSION_NOT_SUPPORTED,
            _ => Status::BAD_REQUEST,
        }
    }
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "malformed HTTP message: {self:?}")
    }
}
impl core::error::Error for ParseError {}

/// Incremental request head parser. Reusable for the next request on the
/// same connection. The first error is permanent.
#[cfg(any(feature = "alloc", verus_only))]
#[derive(Debug)]
pub struct RequestParser(Head<(Method, String, Version)>);
#[cfg(any(feature = "alloc", verus_only))]
impl RequestParser {
    /// Create a parser at a message boundary.
    pub fn new(limits: Limits) -> Self {
        Self(Head::new(limits, true))
    }

    /// Consume a prefix of the input. All of it is consumed unless a head
    /// completes, in which case the rest belongs to the body.
    pub fn parse(&mut self, input: &[u8]) -> Result<(usize, Option<RequestHead>), ParseError> {
        let (used, done) = self.0.parse(input, request_line)?;
        let Some(((method, target, version), headers)) = done else {
            return Ok((used, None));
        };
        let framing = check_host(&target, version, &headers)
            .and_then(|()| request_framing(version, &headers))
            .inspect_err(|&error| self.0.failure = Some(error))?;
        let head = RequestHead {
            method,
            target,
            version,
            headers,
            framing,
        };
        Ok((used, Some(head)))
    }

    /// True if an unfinished head has begun. A skipped empty line does not
    /// begin one.
    pub fn is_partial(&self) -> bool {
        self.0.is_partial()
    }
}

/// Incremental response head parser. The first error is permanent.
#[cfg(any(feature = "alloc", verus_only))]
#[derive(Debug)]
pub struct ResponseParser(Head<(Version, Status)>);
#[cfg(any(feature = "alloc", verus_only))]
impl ResponseParser {
    /// Create a parser at a message boundary.
    pub fn new(limits: Limits) -> Self {
        Self(Head::new(limits, false))
    }

    /// Consume a prefix of the input. All of it is consumed unless a head
    /// completes. Informational responses are returned like any other.
    pub fn parse(&mut self, input: &[u8]) -> Result<(usize, Option<ResponseHead>), ParseError> {
        let (used, done) = self.0.parse(input, status_line)?;
        let head = done.map(|((version, status), headers)| ResponseHead {
            status,
            version,
            headers,
        });
        Ok((used, head))
    }

    /// True if an unfinished head has begun. Unlike a request, a response
    /// cannot start with an empty line.
    pub fn is_partial(&self) -> bool {
        self.0.is_partial()
    }
}

#[cfg_attr(not(any(feature = "alloc", verus_only)), allow(dead_code))]
fn version(bytes: &[u8]) -> Option<Result<Version, ParseError>> {
    match bytes.strip_prefix(b"HTTP/")? {
        b"1.0" => Some(Ok(Version::Http10)),
        [b'1', b'.', b'0'..=b'9'] => Some(Ok(Version::Http11)),
        [b'0'..=b'9', b'.', b'0'..=b'9'] => Some(Err(ParseError::UnsupportedVersion)),
        _ => None,
    }
}

#[cfg(any(feature = "alloc", verus_only))]
fn request_line(line: &[u8]) -> Result<(Method, String, Version), ParseError> {
    let error = ParseError::InvalidRequestLine;
    let line = core::str::from_utf8(line).map_err(|_| error)?;
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(last), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(error);
    };
    let method = Method::parse(method).ok_or(error)?;
    let version = version(last.as_bytes()).ok_or(error)??;
    if !valid_target(&method, target) {
        return Err(ParseError::InvalidTarget);
    }
    Ok((method, target.to_owned(), version))
}

/// The final space may be missing when the reason is empty. Many servers
/// omit it and no boundary depends on it.
#[cfg_attr(not(any(feature = "alloc", verus_only)), allow(dead_code))]
fn status_line(line: &[u8]) -> Result<(Version, Status), ParseError> {
    let error = ParseError::InvalidStatusLine;
    let (first, rest) = line.split_at_checked(8).ok_or(error)?;
    let version = version(first).ok_or(error)??;
    let [b' ', a @ b'0'..=b'9', b @ b'0'..=b'9', c @ b'0'..=b'9', reason @ ..] = rest else {
        return Err(error);
    };
    if !matches!(reason, [] | [b' ', ..]) || !reason.iter().all(|&b| is_text(b)) {
        return Err(error);
    }
    let digit = |b: &u8| u16::from(b - b'0');
    let status = Status::new(digit(a) * 100 + digit(b) * 10 + digit(c)).ok_or(error)?;
    Ok((version, status))
}

/// Host as a name or bracketed IPv6 address without a zone, with an optional decimal port.
pub fn valid_host(host: &[u8]) -> bool {
    let name = |b: &u8| b.is_ascii_alphanumeric() || b"-._~!$&'()*+;=%".contains(b);
    let (host, port) = if let Some(rest) = host.strip_prefix(b"[") {
        let Some(end) = rest.iter().position(|&b| b == b']') else {
            return false;
        };
        let (address, port) = rest.split_at(end);
        let parsed = core::str::from_utf8(address).map(str::parse::<Ipv6Addr>);
        if !matches!(parsed, Ok(Ok(_))) {
            return false;
        }
        (&[][..], &port[1..])
    } else {
        let end = host.iter().position(|&b| b == b':');
        host.split_at(end.unwrap_or(host.len()))
    };
    host.iter().all(name)
        && match port {
            [] => true,
            [b':', digits @ ..] => digits.iter().all(u8::is_ascii_digit),
            _ => false,
        }
}

#[cfg(any(feature = "alloc", verus_only))]
fn check_host(target: &str, version: Version, headers: &Headers) -> Result<(), ParseError> {
    let mut hosts = headers.get_all("host");
    let host = match (hosts.next(), hosts.next()) {
        (Some(host), None) if valid_host(host) => host,
        (None, _) if version == Version::Http10 => return Ok(()),
        _ => return Err(ParseError::InvalidHost),
    };
    match split_absolute(target) {
        // Routers that trust different sources must not see different hosts.
        Some((authority, _)) if !authority.as_bytes().eq_ignore_ascii_case(host) => {
            Err(ParseError::InvalidHost)
        }
        _ => Ok(()),
    }
}

/// How the end of a body is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Framing {
    /// Exactly this many bytes. Zero also means no body.
    Length(u64),
    /// Chunked transfer coding.
    Chunked,
    /// Everything up to the end of the stream. Only for responses.
    UntilClose,
}

#[cfg(any(feature = "alloc", verus_only))]
fn request_framing(version: Version, headers: &Headers) -> Result<Framing, ParseError> {
    Ok(declared_framing(version, headers)?.unwrap_or(Framing::Length(0)))
}

/// Determine the body framing of a response to this method. The length
/// fields of a bodiless response are ignored, including those of a
/// successful response to CONNECT, after which the stream is a tunnel.
#[cfg(any(feature = "alloc", verus_only))]
pub fn response_framing(method: &Method, head: &ResponseHead) -> Result<Framing, ParseError> {
    let tunnel = *method == Method::Connect && (200..300).contains(&head.status.code());
    if *method == Method::Head || head.status.is_bodiless() || tunnel {
        return Ok(Framing::Length(0));
    }
    Ok(declared_framing(head.version, &head.headers)?.unwrap_or(Framing::UntilClose))
}

#[cfg(any(feature = "alloc", verus_only))]
fn declared_framing(version: Version, headers: &Headers) -> Result<Option<Framing>, ParseError> {
    super::declared::declared(headers.raw(), version == Version::Http10)
}

#[cfg(all(test, feature = "alloc"))]
mod tests {
    use super::*;

    #[test]
    fn reservation_respects_head_budget() {
        let limits = Limits {
            head_bytes: 64,
            headers: 2,
            ..Limits::default()
        };
        let mut parser = RequestParser::new(limits);
        assert_eq!(parser.parse(&[]).unwrap(), (0, None));
        assert_eq!(parser.0.incoming.target(0).0.capacity(), 0);
        let offered = [b'a'; 4096];
        assert_eq!(
            parser.parse(&offered).unwrap_err(),
            ParseError::HeadTooLarge
        );
        let (text, _) = parser.0.incoming.target(0);
        assert!(text.capacity() <= limits.head_bytes, "{}", text.capacity());
    }
}
