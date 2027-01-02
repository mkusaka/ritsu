//! Errors shared by the server and the client.
use crate::proto::{InvalidHeader, ParseError};
use std::{fmt, io};

/// The operation whose deadline expired.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Phase {
    /// A deadline set by the application, with a label for the operation.
    Application(&'static str),
    /// Waiting for room in the client's connection pool.
    ConnectionLimit,
    /// Opening a client connection.
    Connect,
    /// Setting up an accepted connection before serving requests.
    ConnectionSetup,
    /// Reading the request head.
    RequestHead,
    /// Reading the response head.
    ResponseHead,
    /// Reading the request or response body.
    Body,
    /// Writing to the stream, including flushing and closing the write half.
    Write,
    /// Waiting for an HTTP/2 stream to finish cleanup.
    StreamCleanup,
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Application(label) => label,
            Self::ConnectionLimit => "connection limit",
            Self::Connect => "connect",
            Self::ConnectionSetup => "connection setup",
            Self::RequestHead => "request head",
            Self::ResponseHead => "response head",
            Self::Body => "body",
            Self::Write => "write",
            Self::StreamCleanup => "stream cleanup",
        })
    }
}

/// A failed operation on an HTTP connection.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The byte stream failed.
    Io(io::Error),
    /// The peer sent a message this crate refuses to interpret.
    Parse(ParseError),
    /// The application supplied an invalid outgoing field.
    Header(InvalidHeader),
    /// This phase exceeded its configured limit.
    Timeout(Phase),
    /// The peer closed the stream inside a message or before a response.
    UnexpectedEof,
    /// A body exceeded the limit given to read it.
    BodyTooLarge,
    /// The call is not valid in the current state of the exchange.
    InvalidState(&'static str),
    /// A server switched protocols unasked or sent too many interim responses.
    UnexpectedInterim,
    /// The request is valid, but this server does not implement it.
    Unsupported(&'static str),
    /// The HTTP/2 driver ended the connection with this protocol code.
    #[cfg(feature = "unstable-h2")]
    Http2(ritsu_http_proto::h2::streams::Error),
    /// The request handler panicked.
    HandlerPanicked,
    /// Any other failure chosen by a handler.
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl Error {
    /// Wrap an application error.
    pub fn other(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Other(error.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "stream failed: {error}"),
            Self::Parse(error) => error.fmt(f),
            Self::Header(error) => error.fmt(f),
            Self::Timeout(phase) => write!(f, "timed out: {phase}"),
            Self::UnexpectedEof => f.write_str("unexpected end of stream"),
            Self::BodyTooLarge => f.write_str("body exceeds the limit"),
            Self::InvalidState(what) => f.write_str(what),
            Self::UnexpectedInterim => f.write_str("unexpected informational response"),
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
            #[cfg(feature = "unstable-h2")]
            Self::Http2(code) => write!(f, "HTTP/2 connection ended: {code:?}"),
            Self::HandlerPanicked => f.write_str("request handler panicked"),
            Self::Other(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
            Self::Header(error) => Some(error),
            Self::Other(error) => Some(&**error),
            _ => None,
        }
    }
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<Box<dyn std::error::Error + Send + Sync>> for Error {
    fn from(error: Box<dyn std::error::Error + Send + Sync>) -> Self {
        Self::Other(error)
    }
}
/// From a timeout set by the application itself.
impl From<ritsu::time::Elapsed> for Error {
    fn from(_: ritsu::time::Elapsed) -> Self {
        Self::Timeout(Phase::Application("application"))
    }
}
impl From<ParseError> for Error {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}
impl From<InvalidHeader> for Error {
    fn from(error: InvalidHeader) -> Self {
        Self::Header(error)
    }
}
