//! A strict bounded parser for one HTTP/1.1 message head.
use std::fmt;

const MAX_BYTES: usize = 16 * 1024;
const MAX_FIELDS: usize = 100;

/// A message head that is not acceptable HTTP/1.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeadError {
    /// More than 16 KiB or 100 header fields.
    TooLarge,
    /// A carriage return or line feed without its partner.
    LineEnding,
    /// The request or status line is malformed or not HTTP/1.1.
    StartLine,
    /// A header field is malformed.
    Field,
}

impl fmt::Display for HeadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "message head too large",
            Self::LineEnding => "lines must end with CRLF",
            Self::StartLine => "malformed start line",
            Self::Field => "malformed header field",
        })
    }
}
impl std::error::Error for HeadError {}

pub(crate) type Fields = Vec<(String, Vec<u8>)>;

/// Fields whose values Debug output shows. Any other can carry a credential,
/// also Sec-WebSocket-Protocol, where browsers have to put tokens.
const SHOWN: [&str; 12] = [
    "host",
    "upgrade",
    "connection",
    "origin",
    "user-agent",
    "content-length",
    "transfer-encoding",
    "sec-websocket-accept",
    "sec-websocket-extensions",
    "sec-websocket-key",
    "sec-websocket-version",
    "server",
];

/// Header fields for Debug output, with most values left out.
pub(crate) struct Redacted<I>(pub I);

impl<'a, I> fmt::Debug for Redacted<I>
where
    I: Iterator<Item = (&'a str, &'a [u8])> + Clone,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fields = self.0.clone().map(|(name, value)| {
            let shown = SHOWN.iter().any(|other| name.eq_ignore_ascii_case(other));
            let value = match shown {
                true => value.escape_ascii().to_string(),
                false => "<redacted>".to_owned(),
            };
            (name, value)
        });
        f.debug_map().entries(fields).finish()
    }
}

/// A request target for Debug output, without its query.
pub(crate) fn redacted_target(target: &str) -> String {
    match target.split_once('?') {
        Some((path, _)) => format!("{path}?<redacted>"),
        None => target.to_owned(),
    }
}

/// Collects bytes up to the empty line.
#[derive(Default)]
pub(crate) struct HeadReader(Vec<u8>);

/// The length only. The bytes can hold a credential.
impl fmt::Debug for HeadReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HeadReader({} bytes)", self.0.len())
    }
}

impl HeadReader {
    /// Return the number of bytes used once the head is complete. The rest of
    /// the input belongs to what follows. Otherwise all input was used.
    pub(crate) fn feed(&mut self, input: &[u8]) -> Result<Option<usize>, HeadError> {
        for (index, byte) in input.iter().enumerate() {
            if self.0.len() == MAX_BYTES {
                return Err(HeadError::TooLarge);
            }
            if (self.0.last() == Some(&b'\r')) != (*byte == b'\n') {
                return Err(HeadError::LineEnding);
            }
            self.0.push(*byte);
            if self.0.ends_with(b"\r\n\r\n") {
                return Ok(Some(index + 1));
            }
        }
        Ok(None)
    }

    /// Split a complete head into its start line and fields.
    pub(crate) fn parse(&self) -> Result<(&str, Fields), HeadError> {
        let head = self.0.strip_suffix(b"\r\n\r\n").unwrap_or(&self.0);
        let mut lines = head.split(|b| *b == b'\n').map(|line| {
            // The reader only admits line feeds after a carriage return.
            line.strip_suffix(b"\r").unwrap_or(line)
        });
        let start = lines.next().unwrap_or_default();
        let start = std::str::from_utf8(start).map_err(|_| HeadError::StartLine)?;
        let mut fields = Fields::new();
        for line in lines {
            if fields.len() == MAX_FIELDS {
                return Err(HeadError::TooLarge);
            }
            let colon = line.iter().position(|b| *b == b':');
            let (name, value) = line.split_at(colon.ok_or(HeadError::Field)?);
            let name = std::str::from_utf8(name).map_err(|_| HeadError::Field)?;
            let value = &value[1..];
            // This also rejects folded lines and space before the colon.
            if !is_token(name) || !is_value(value) {
                return Err(HeadError::Field);
            }
            fields.push((name.to_owned(), value.trim_ascii().to_vec()));
        }
        Ok((start, fields))
    }
}

pub(crate) fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Field content: no control characters except a tab.
pub(crate) fn is_value(bytes: &[u8]) -> bool {
    bytes.iter().all(|b| *b == b'\t' || !b.is_ascii_control())
}

/// Characters of a request target. A fragment is not part of it.
pub(crate) fn is_target(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic() && b != b'#')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(bytes: &[u8]) -> Result<Option<(String, Fields)>, HeadError> {
        let mut whole = HeadReader::default();
        let mut single = HeadReader::default();
        let result = whole.feed(bytes);
        let mut stepped = Ok(None);
        for (index, byte) in bytes.iter().enumerate() {
            stepped = single.feed(&[*byte]).map(|n| n.map(|n| index + n));
            if stepped != Ok(None) {
                break;
            }
        }
        assert_eq!(result, stepped, "split independent");
        if result?.is_none() {
            return Ok(None);
        }
        let (start, fields) = whole.parse()?;
        Ok(Some((start.to_owned(), fields)))
    }

    #[test]
    fn heads() {
        let (start, fields) = run(b"GET / HTTP/1.1\r\nA:b\r\nC: \t d e \r\nE:\r\n\r\nrest")
            .unwrap()
            .unwrap();
        assert_eq!(start, "GET / HTTP/1.1");
        assert_eq!(
            fields,
            [("A", "b"), ("C", "d e"), ("E", "")].map(|(n, v)| (n.to_owned(), v.into()))
        );
        assert_eq!(run(b"GET / HTTP/1.1\r\nA:b\r\n"), Ok(None));
        for (bytes, error) in [
            (&b"X\nA:b\r\n\r\n"[..], HeadError::LineEnding),
            (b"X\r\rA:b\r\n\r\n", HeadError::LineEnding),
            (b"X\r\n A:b\r\n\r\n", HeadError::Field),
            (b"X\r\nA:b\r\n c\r\n\r\n", HeadError::Field),
            (b"X\r\nA :b\r\n\r\n", HeadError::Field),
            (b"X\r\n:b\r\n\r\n", HeadError::Field),
            (b"X\r\nAb\r\n\r\n", HeadError::Field),
            (b"X\r\nA:\0\r\n\r\n", HeadError::Field),
            (b"X\r\nA:b\x0c\r\n\r\n", HeadError::Field),
            (b"\xff\r\nA:b\r\n\r\n", HeadError::StartLine),
        ] {
            assert_eq!(run(bytes), Err(error), "{bytes:?}");
        }
        assert_eq!(run(&[b'a'; MAX_BYTES]), Ok(None));
        assert_eq!(run(&[b'a'; MAX_BYTES + 1]), Err(HeadError::TooLarge));
        let many = |n| [b"X\r\n".to_vec(), b"A:b\r\n".repeat(n), b"\r\n".to_vec()].concat();
        assert_eq!(run(&many(100)).unwrap().unwrap().1.len(), 100);
        assert_eq!(run(&many(101)), Err(HeadError::TooLarge));
    }
}
