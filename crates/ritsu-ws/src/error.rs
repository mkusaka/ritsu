use crate::{
    frame::ProtocolError,
    handshake::{HandshakeError, HeadError, Rejection},
};
use std::{fmt, io};

/// A failure of a connection or its handshake.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// This field of [`Config`](crate::Config) has an unusable value.
    Config(&'static str),
    /// The stream failed.
    Io(io::Error),
    /// The peer violated the protocol or a limit. It was told so with a close
    /// frame, as far as the stream accepted one in time.
    Protocol(ProtocolError),
    /// The stream ended without a close frame. Data may be missing.
    Eof,
    /// Nothing can be sent any more, because either side started to close.
    Closed,
    /// The peer did not complete the closing handshake in time.
    CloseTimeout,
    /// The opening handshake took longer than the configured limit.
    HandshakeTimeout,
    /// The stream took no byte of pending output for the configured time. A
    /// frame may be cut short, so nothing can be sent any more.
    SendTimeout,
    /// The peer was silent for longer than the configured limit.
    IdleTimeout,
    /// The peer did not finish a message within the configured limit.
    MessageTimeout,
    /// The client handshake failed.
    Handshake(HandshakeError),
    /// The server refused the request and sent this answer.
    Rejected(Rejection),
    /// The server received a malformed request head.
    Request(HeadError),
}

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
