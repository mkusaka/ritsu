//! TLS for Ritsu byte streams. rustls does all protocol and cryptographic
//! work. This crate only moves its records over an [`AsyncRead`] and
//! [`AsyncWrite`] stream.
//!
//! See [`TlsStream`] for the exact buffering and cancellation guarantees.
//!
//! [`AsyncRead`]: ritsu::io::AsyncRead
//! [`AsyncWrite`]: ritsu::io::AsyncWrite
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use rustls;

mod handshake;
mod stream;
mod wire;

pub use handshake::{Acceptor, Connector};
pub use stream::TlsStream;
