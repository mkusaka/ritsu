use crate::{
    frame::ProtocolError,
    handshake::{HandshakeError, HeadError, Rejection},
};
use std::{fmt, io};

use io::Error as IoError;
#[path = "public_error.rs"]
mod public_error;
pub use public_error::Error;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Config(field) => return write!(f, "invalid WebSocket {field}"),
            Self::Io(_) => "WebSocket stream failed",
            Self::Protocol(_) => "peer violated the WebSocket protocol",
            Self::Eof => "stream ended without a close frame",
            Self::Closed => "WebSocket is closing or closed",
            Self::CloseTimeout => "peer did not complete the close in time",
            Self::HandshakeTimeout => "WebSocket handshake took too long",
            Self::SendTimeout => "peer stopped reading",
            Self::IdleTimeout => "peer was silent for too long",
            Self::MessageTimeout => "peer did not finish a message in time",
            Self::Handshake(_) => "WebSocket handshake failed",
            Self::Rejected(_) => "upgrade request refused",
            Self::Request(_) => "malformed upgrade request",
        })
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Protocol(error) => Some(error),
            Self::Handshake(error) => Some(error),
            Self::Rejected(error) => Some(error),
            Self::Request(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<HandshakeError> for Error {
    fn from(error: HandshakeError) -> Self {
        Self::Handshake(error)
    }
}

/// Keeps an I/O error as it is and gives other errors a fitting kind.
impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        let kind = match error {
            Error::Io(error) => return error,
            Error::Eof => io::ErrorKind::UnexpectedEof,
            Error::Closed => io::ErrorKind::BrokenPipe,
            Error::Config(_) => io::ErrorKind::InvalidInput,
            Error::Protocol(_) | Error::Handshake(_) | Error::Request(_) => {
                io::ErrorKind::InvalidData
            }
            Error::Rejected(_) => io::ErrorKind::PermissionDenied,
            Error::CloseTimeout
            | Error::HandshakeTimeout
            | Error::SendTimeout
            | Error::IdleTimeout
            | Error::MessageTimeout => io::ErrorKind::TimedOut,
        };
        Self::new(kind, error)
    }
}
