//! WebSocket (RFC 6455) for Ritsu byte streams.
//!
//! [`WebSocket`] runs over any stream with [`AsyncRead`](ritsu::io::AsyncRead)
//! and [`AsyncWrite`](ritsu::io::AsyncWrite). Create one with [`accept`],
//! [`connect`], or [`WebSocket::new`] after another component did the upgrade.
//!
//! [`frame`] is a codec without I/O. [`handshake`] turns request headers into
//! a response and checks the response on the client.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod connection;
mod error;
pub mod frame;
pub mod handshake;
mod head;
#[cfg(feature = "http")]
pub mod http;
mod limit;
mod message;
mod session;
mod split;
mod utf8;

pub use connection::{accept, connect, WebSocket};
pub use error::Error;
pub use message::{CloseCode, CloseFrame, Message, Payload};
pub use session::Config;
pub use split::{Receiver, ReuniteError, Sender};

/// Compiles the examples of the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
