//! Incremental body decoding.
use super::{
    encode::is_forbidden_trailer,
    headers::{is_text, is_token},
    parse::{push_header, Line},
    Framing, Headers, Limits, ParseError,
};

/// One step of body decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyEvent<'a> {
    /// All input was consumed without completing anything.
    NeedInput,
    /// A nonempty piece of the body.
    Data(&'a [u8]),
    /// The body is complete. Unconsumed input belongs to the next message.
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chunk {
    Size,
    Data(u64),
    /// Expecting CRLF after data. True once CR has been seen.
    DataEnd(bool),
    Trailers,
    Done,
}

/// Decoder for the chunked transfer coding. The first error is permanent.
///
/// Whitespace around a chunk size is rejected, though RFC 9112 lets a
/// recipient accept it before an extension. Extensions are checked against
/// their grammar and otherwise ignored.
#[derive(Debug)]
pub struct ChunkedDecoder {
    limits: Limits,
    state: Chunk,
    line: Line,
    extensions: usize,
    trailer_bytes: usize,
    trailers: Headers,
    failure: Option<ParseError>,
}

impl ChunkedDecoder {
    /// Create a decoder at the first chunk size line.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            state: Chunk::Size,
            line: Line::default(),
            extensions: 0,
            trailer_bytes: 0,
            trailers: Headers::new(),
            failure: None,
        }
    }

    /// Return the number of consumed bytes and what they completed. A data
    /// event has at most max bytes, which must not be zero.
    pub fn decode<'a>(
        &mut self,
        input: &'a [u8],
        max: usize,
    ) -> Result<(usize, BodyEvent<'a>), ParseError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let mut used = 0;
        loop {
            if self.state == Chunk::Done {
                return Ok((used, BodyEvent::End));
            }
            let rest = &input[used..];
            let Some(&byte) = rest.first() else {
                return Ok((used, BodyEvent::NeedInput));
            };
            if let Chunk::Data(left) = &mut self.state {
                let data = take(rest, left, max);
                if *left == 0 {
                    self.state = Chunk::DataEnd(false);
                }
                return Ok((used + data.len(), BodyEvent::Data(data)));
            }
            used += 1;
            if let Err(error) = self.step(byte) {
                self.failure = Some(error);
                return Err(error);
            }
        }
    }

    /// True once the last chunk and its trailers have been consumed.
    pub fn is_done(&self) -> bool {
        self.state == Chunk::Done
    }

    /// Fields received after the last chunk. Complete once decoding ends.
    pub fn trailers(&self) -> &Headers {
        &self.trailers
    }

    fn step(&mut self, byte: u8) -> Result<(), ParseError> {
        match self.state {
            Chunk::Size => {
                let limit = self.limits.chunk_line;
                let error = ParseError::ChunkExtensionTooLong;
                if self.line.push(byte, limit, error)? {
                    let (size, extension) = chunk_size(&self.line.bytes)?;
                    self.extensions = self
                        .extensions
                        .checked_add(extension)
                        .filter(|&n| n <= self.limits.chunk_extension_bytes)
                        .ok_or(error)?;
                    self.line.bytes.clear();
                    self.state = match size {
                        0 => Chunk::Trailers,
                        size => Chunk::Data(size),
                    };
                }
            }
            Chunk::DataEnd(seen) => {
                self.state = match (seen, byte) {
                    (false, b'\r') => Chunk::DataEnd(true),
                    (true, b'\n') => Chunk::Size,
                    _ => return Err(ParseError::InvalidChunkEnd),
                }
            }
            Chunk::Trailers => {
                if self.trailer_bytes >= self.limits.trailer_bytes {
                    return Err(ParseError::TrailersTooLarge);
                }
                self.trailer_bytes += 1;
                let limit = self.limits.header_line;
                if self.line.push(byte, limit, ParseError::HeaderTooLong)? {
                    let line = &self.line.bytes;
                    if line.is_empty() {
                        self.state = Chunk::Done;
                        return Ok(());
                    }
                    push_header(&mut self.trailers, line, self.limits.headers)?;
                    let last = self.trailers.iter().last();
                    if last.is_some_and(|(name, _)| is_forbidden_trailer(name)) {
                        return Err(ParseError::ForbiddenTrailer);
                    }
                    self.line.bytes.clear();
                }
            }
            Chunk::Data(_) | Chunk::Done => unreachable!("handled by decode"),
        }
        Ok(())
    }
}

fn take<'a>(input: &'a [u8], left: &mut u64, max: usize) -> &'a [u8] {
    let whole = usize::try_from(*left).unwrap_or(usize::MAX);
    let data = &input[..input.len().min(max).min(whole)];
    *left -= data.len() as u64;
    data
}

/// Return the size and the length of the extension part.
fn chunk_size(line: &[u8]) -> Result<(u64, usize), ParseError> {
    let end = line.iter().position(|b| !b.is_ascii_hexdigit());
    let (digits, extension) = line.split_at(end.unwrap_or(line.len()));
    if digits.is_empty() || !matches!(extension, [] | [b';', ..]) {
        return Err(ParseError::InvalidChunkSize);
    }
    let size = digits.iter().try_fold(0u64, |size, &b| {
        let digit = char::from(b).to_digit(16)?;
        Some(size.checked_mul(16)? | u64::from(digit))
    });
    let size = size.ok_or(ParseError::InvalidChunkSize)?;
    if !valid_extensions(extension) {
        return Err(ParseError::InvalidChunkExtension);
    }
    Ok((size, extension.len()))
}

/// Zero or more of a semicolon, a token, and optionally an equals sign with
/// a token or quoted string.
fn valid_extensions(mut rest: &[u8]) -> bool {
    fn token(rest: &[u8]) -> Option<&[u8]> {
        let end = rest.iter().position(|&b| !is_token(&[b]));
        let end = end.unwrap_or(rest.len());
        (end > 0).then(|| &rest[end..])
    }
    fn quoted(rest: &[u8]) -> Option<&[u8]> {
        let mut bytes = rest.iter().enumerate();
        while let Some((index, &byte)) = bytes.next() {
            let text = match byte {
                b'"' => return Some(&rest[index + 1..]),
                b'\\' => *bytes.next()?.1,
                other => other,
            };
            if !is_text(text) {
                return None;
            }
        }
        None
    }
    while !rest.is_empty() {
        let Some(tail) = rest.strip_prefix(b";").and_then(token) else {
            return false;
        };
        rest = tail;
        if let Some(value) = rest.strip_prefix(b"=") {
            let tail = match value.strip_prefix(b"\"") {
                Some(text) => quoted(text),
                None => token(value),
            };
            let Some(tail) = tail else {
                return false;
            };
            rest = tail;
        }
    }
    true
}

#[derive(Debug)]
enum Kind {
    Length(u64),
    Chunked(ChunkedDecoder),
    UntilClose { ended: bool },
}

/// Decoder for a body with any framing.
#[derive(Debug)]
pub struct BodyDecoder(Kind);

impl BodyDecoder {
    /// Start decoding right after a message head.
    pub fn new(framing: Framing, limits: Limits) -> Self {
        Self(match framing {
            Framing::Length(length) => Kind::Length(length),
            Framing::Chunked => Kind::Chunked(ChunkedDecoder::new(limits)),
            Framing::UntilClose => Kind::UntilClose { ended: false },
        })
    }

    /// Return the number of consumed bytes and what they completed. A data
    /// event has at most max bytes, which must not be zero.
    pub fn decode<'a>(
        &mut self,
        input: &'a [u8],
        max: usize,
    ) -> Result<(usize, BodyEvent<'a>), ParseError> {
        let mut unlimited = u64::MAX;
        let left = match &mut self.0 {
            Kind::Chunked(decoder) => return decoder.decode(input, max),
            Kind::Length(0) | Kind::UntilClose { ended: true } => return Ok((0, BodyEvent::End)),
            Kind::Length(left) => left,
            Kind::UntilClose { .. } => &mut unlimited,
        };
        let data = take(input, left, max);
        if data.is_empty() {
            return Ok((0, BodyEvent::NeedInput));
        }
        Ok((data.len(), BodyEvent::Data(data)))
    }

    /// Record the end of the stream. Returns false if it truncated the body.
    pub fn end_input(&mut self) -> bool {
        if let Kind::UntilClose { ended } = &mut self.0 {
            *ended = true;
        }
        self.is_done()
    }

    /// True once nothing of this body remains on the stream.
    pub fn is_done(&self) -> bool {
        match &self.0 {
            Kind::Length(left) => *left == 0,
            Kind::Chunked(decoder) => decoder.is_done(),
            Kind::UntilClose { ended } => *ended,
        }
    }

    /// Bytes left to receive, if the framing announces a length.
    pub fn remaining(&self) -> Option<u64> {
        match &self.0 {
            Kind::Length(left) => Some(*left),
            _ => None,
        }
    }

    /// Trailer fields of a complete chunked body.
    pub fn trailers(&self) -> Option<&Headers> {
        match &self.0 {
            Kind::Chunked(decoder) if decoder.is_done() => Some(decoder.trailers()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cumulative_extensions_cannot_wrap() {
        let mut decoder = ChunkedDecoder::new(Limits {
            chunk_extension_bytes: usize::MAX,
            ..Limits::default()
        });
        decoder.extensions = usize::MAX - 1;
        assert_eq!(
            decoder.decode(b"1;a\r\n", 1).unwrap_err(),
            ParseError::ChunkExtensionTooLong
        );
        assert_eq!(
            decoder.decode(b"x", 1).unwrap_err(),
            ParseError::ChunkExtensionTooLong
        );
    }
}
