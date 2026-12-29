//! Limits and errors for the heads that this crate reads itself.
use ritsu_http_proto::{Limits, ParseError};
use std::fmt;

/// A message head that is not acceptable HTTP/1.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeadError {
    /// More than 16 KiB, a line above 8 KiB or more than 100 header fields.
    TooLarge,
    /// A carriage return or line feed without its partner.
    LineEnding,
    /// The request or status line is malformed or older than HTTP/1.1.
    StartLine,
    /// A header field is malformed, or Host or the length of the body are
    /// missing, repeated or contradictory.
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

impl From<ParseError> for HeadError {
    fn from(error: ParseError) -> Self {
        use ParseError::*;
        match error {
            BareCr | BareLf => Self::LineEnding,
            StartLineTooLong | HeaderTooLong | TooManyHeaders | HeadTooLarge => Self::TooLarge,
            InvalidRequestLine | InvalidTarget | InvalidStatusLine | UnsupportedVersion => {
                Self::StartLine
            }
            _ => Self::Field,
        }
    }
}

/// A handshake needs less than other requests, which carry larger cookies.
pub(crate) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.head_bytes = 16 * 1024;
    limits
}
