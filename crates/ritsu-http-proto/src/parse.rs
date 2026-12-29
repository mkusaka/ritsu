//! Incremental message heads and the framing rules of RFC 9112 section 6.
use super::{
    framing::{
        boundary, coding_step, consistent, head_line, head_part, is_text, line_byte, number,
        Boundary, Coding, HeadPart, LineStep,
    },
    headers::{is_token, trim, Incoming},
    message::{split_absolute, valid_target},
    packed::head_size,
    Headers, InvalidHeader, Method, RequestHead, ResponseHead, Status, Version,
};
use std::{fmt, net::Ipv6Addr};

/// Bounds on everything a peer can make a parser retain or skip. A line
/// excludes its CRLF. Totals include every byte on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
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
impl std::error::Error for ParseError {}
impl From<InvalidHeader> for ParseError {
    fn from(error: InvalidHeader) -> Self {
        match error {
            InvalidHeader::Name => Self::InvalidHeaderName,
            InvalidHeader::Value => Self::InvalidHeaderValue,
        }
    }
}

/// Accumulates one CRLF-terminated line. Judging each byte as it arrives
/// makes the result independent of how the input was split.
#[derive(Default)]
pub(super) struct Line {
    pub bytes: Vec<u8>,
    cr: bool,
}
/// The length only. A partial line can hold a credential.
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line({} bytes)", self.bytes.len())
    }
}
impl Line {
    /// Return true when the line is complete. The caller then takes it.
    pub fn push(
        &mut self,
        byte: u8,
        limit: usize,
        too_long: ParseError,
    ) -> Result<bool, ParseError> {
        interpret(
            line_byte(&mut self.bytes, &mut self.cr, byte, limit),
            too_long,
        )
    }
}

/// True if the line is complete.
fn interpret(step: LineStep, too_long: ParseError) -> Result<bool, ParseError> {
    match step {
        LineStep::Complete => Ok(true),
        LineStep::More => Ok(false),
        LineStep::BareCr => Err(ParseError::BareCr),
        LineStep::BareLf => Err(ParseError::BareLf),
        LineStep::TooLong => Err(too_long),
    }
}

/// As [Line::push], for a header or trailer line.
pub(super) fn field_byte(
    incoming: &mut Incoming,
    cr: &mut bool,
    byte: u8,
    limit: usize,
) -> Result<bool, ParseError> {
    let (text, limit) = incoming.target(limit);
    interpret(line_byte(text, cr, byte, limit), ParseError::HeaderTooLong)
}

/// Accept the collected header or trailer line and return its name.
pub(super) fn push_header(incoming: &mut Incoming, limit: usize) -> Result<&[u8], ParseError> {
    use super::field_line::{field_colon, FieldError};
    let colon =
        field_colon(incoming.line(), incoming.fields(), limit).map_err(|error| match error {
            FieldError::Fold => ParseError::ObsoleteFold,
            FieldError::MissingColon => ParseError::InvalidHeaderName,
            FieldError::Space => ParseError::WhitespaceBeforeColon,
            FieldError::Limit => ParseError::TooManyHeaders,
        })?;
    incoming.push(colon).map_err(Into::into)
}

/// State shared by both message directions. T is the parsed start line.
struct Head<T> {
    limits: Limits,
    /// The start line, then the fields.
    incoming: Incoming,
    cr: bool,
    total: usize,
    start: Option<T>,
    // A server tolerates one empty line, which some clients append to a body.
    skip_blank: bool,
    failure: Option<ParseError>,
}
/// Without the start line, whose target can hold a credential.
impl<T> fmt::Debug for Head<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Head")
            .field("incoming", &self.incoming)
            .field("total", &self.total)
            .field("started", &self.start.is_some())
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}
impl<T> Head<T> {
    fn new(limits: Limits, skip_blank: bool) -> Self {
        Self {
            limits,
            incoming: Incoming::default(),
            cr: false,
            total: 0,
            start: None,
            skip_blank,
            failure: None,
        }
    }

    fn is_partial(&self) -> bool {
        self.start.is_some() || !self.incoming.is_empty()
    }

    fn parse(
        &mut self,
        input: &[u8],
        start: fn(&[u8]) -> Result<T, ParseError>,
    ) -> Result<(usize, Option<(T, Headers)>), ParseError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.read_head(input, start);
        if let Err(error) = result {
            self.failure = Some(error);
        }
        result
    }

    fn read_head(
        &mut self,
        input: &[u8],
        start: fn(&[u8]) -> Result<T, ParseError>,
    ) -> Result<(usize, Option<(T, Headers)>), ParseError> {
        if !input.is_empty() && self.incoming.is_empty() {
            let size = head_size(
                input,
                self.limits.headers,
                self.total,
                self.limits.head_bytes,
            );
            self.incoming.reserve(size);
        }
        let mut used = 0;
        while used < input.len() {
            let (limit, error) = match self.start {
                None => (self.limits.start_line, ParseError::StartLineTooLong),
                Some(_) => (self.limits.header_line, ParseError::HeaderTooLong),
            };
            // The scanner counts from the start of the buffer.
            let (text, limit) = self.incoming.target(limit);
            let (n, step) = head_line(
                text,
                &mut self.cr,
                &input[used..],
                limit,
                &mut self.total,
                self.limits.head_bytes,
            )
            .ok_or(ParseError::HeadTooLarge)?;
            used += n;
            if !interpret(step, error)? {
                continue;
            }
            let line = self.incoming.line();
            match head_part(
                self.start.is_some(),
                line.is_empty(),
                self.skip_blank,
                self.total,
            ) {
                HeadPart::LeadingBlank => (),
                HeadPart::Start => {
                    self.start = Some(start(line)?);
                    self.incoming.begin();
                }
                HeadPart::Field => {
                    push_header(&mut self.incoming, self.limits.headers)?;
                }
                HeadPart::End => {
                    self.total = 0;
                    let headers = self.incoming.take();
                    return Ok((used, self.start.take().map(|start| (start, headers))));
                }
            }
        }
        Ok((used, None))
    }
}

/// Incremental request head parser. Reusable for the next request on the
/// same connection. The first error is permanent.
#[derive(Debug)]
pub struct RequestParser(Head<(Method, String, Version)>);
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
#[derive(Debug)]
pub struct ResponseParser(Head<(Version, Status)>);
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

    /// True if an unfinished head has begun. A skipped empty line does not
    /// begin one.
    pub fn is_partial(&self) -> bool {
        self.0.is_partial()
    }
}

fn version(bytes: &[u8]) -> Option<Result<Version, ParseError>> {
    match bytes.strip_prefix(b"HTTP/")? {
        b"1.0" => Some(Ok(Version::Http10)),
        [b'1', b'.', b'0'..=b'9'] => Some(Ok(Version::Http11)),
        [b'0'..=b'9', b'.', b'0'..=b'9'] => Some(Err(ParseError::UnsupportedVersion)),
        _ => None,
    }
}

fn request_line(line: &[u8]) -> Result<(Method, String, Version), ParseError> {
    let error = ParseError::InvalidRequestLine;
    let line = std::str::from_utf8(line).map_err(|_| error)?;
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
        let parsed = std::str::from_utf8(address).map(str::parse::<Ipv6Addr>);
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
pub enum Framing {
    /// Exactly this many bytes. Zero also means no body.
    Length(u64),
    /// Chunked transfer coding.
    Chunked,
    /// Everything up to the end of the stream. Only for responses.
    UntilClose,
}

fn request_framing(version: Version, headers: &Headers) -> Result<Framing, ParseError> {
    Ok(declared_framing(version, headers)?.unwrap_or(Framing::Length(0)))
}

/// Determine the body framing of a response to this method. The length
/// fields of a bodiless response are ignored, including those of a
/// successful response to CONNECT, after which the stream is a tunnel.
pub fn response_framing(method: &Method, head: &ResponseHead) -> Result<Framing, ParseError> {
    let tunnel = *method == Method::Connect && (200..300).contains(&head.status.code());
    if *method == Method::Head || head.status.is_bodiless() || tunnel {
        return Ok(Framing::Length(0));
    }
    Ok(declared_framing(head.version, &head.headers)?.unwrap_or(Framing::UntilClose))
}

fn declared_framing(version: Version, headers: &Headers) -> Result<Option<Framing>, ParseError> {
    let length = content_length(headers)?;
    match boundary(
        length,
        headers.contains("transfer-encoding"),
        version == Version::Http10,
    ) {
        Boundary::Plain => return Ok(length.map(Framing::Length)),
        Boundary::Ambiguous => return Err(ParseError::AmbiguousLength),
        Boundary::InvalidVersion => return Err(ParseError::InvalidTransferEncoding),
        Boundary::CheckCoding => (),
    }
    let mut state = Coding::Start;
    for value in headers.get_all("transfer-encoding") {
        for token in value.split(|&b| b == b',').map(trim) {
            let chunked = token.eq_ignore_ascii_case(b"chunked");
            state = coding_step(state, chunked || is_token(token), chunked);
            if matches!(state, Coding::Invalid) {
                return Err(ParseError::InvalidTransferEncoding);
            }
        }
    }
    match state {
        Coding::Chunked => Ok(Some(Framing::Chunked)),
        Coding::Unsupported => Err(ParseError::UnsupportedTransferEncoding),
        _ => Err(ParseError::InvalidTransferEncoding),
    }
}

/// Identical repeated values collapse. Any difference is an error.
fn content_length(headers: &Headers) -> Result<Option<u64>, ParseError> {
    let mut length = None;
    for value in headers
        .get_all("content-length")
        .flat_map(|value| value.split(|&b| b == b','))
    {
        let value = number(trim(value), 10).ok_or(ParseError::InvalidContentLength)?;
        if !consistent(length, value) {
            return Err(ParseError::ConflictingContentLength);
        }
        length = Some(value);
    }
    Ok(length)
}

#[cfg(test)]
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
        let offered = [b'a'; 4096];
        assert_eq!(
            parser.parse(&offered).unwrap_err(),
            ParseError::HeadTooLarge
        );
        let (text, _) = parser.0.incoming.target(0);
        assert!(text.capacity() <= limits.head_bytes, "{}", text.capacity());
    }
}
