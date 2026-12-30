use super::{HandshakeError, HeadError, IoError, ProtocolError, Rejection};
#[cfg(verus_only)]
use vstd::prelude::*;

/// A failure of a connection or its handshake.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// This field of [`Config`](crate::Config) has an unusable value.
    Config(&'static str),
    /// The stream failed.
    Io(IoError),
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
