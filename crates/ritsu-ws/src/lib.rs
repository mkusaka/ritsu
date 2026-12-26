//! WebSocket (RFC 6455) for Ritsu byte streams.
//!
//! [`frame`] is a codec without I/O. [`handshake`] turns request headers into
//! a response and checks the response on the client.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod frame;
pub mod handshake;
mod head;
mod message;
mod utf8;

pub use message::{CloseCode, CloseFrame, Message, Payload};
