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

#[cfg(any(feature = "aws-lc-rs", feature = "ring"))]
mod config;
mod handshake;
#[cfg(feature = "http")]
pub mod http;
mod stream;
mod wire;

#[cfg(all(
    feature = "platform-verifier",
    any(feature = "aws-lc-rs", feature = "ring")
))]
pub use config::platform_client_config;
#[cfg(all(feature = "webpki-roots", any(feature = "aws-lc-rs", feature = "ring")))]
pub use config::webpki_client_config;
#[cfg(any(feature = "aws-lc-rs", feature = "ring"))]
pub use config::{
    client_config, client_config_with_identity, crypto_provider, server_config,
    server_config_with_client_auth,
};
pub use handshake::{Accepting, Acceptor, Connector};
pub use stream::TlsStream;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
