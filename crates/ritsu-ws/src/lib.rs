//! WebSocket (RFC 6455) for Ritsu byte streams.
//!
//! [`frame`] is a codec without I/O.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod frame;
mod message;
mod utf8;

pub use message::{CloseCode, CloseFrame, Message, Payload};
