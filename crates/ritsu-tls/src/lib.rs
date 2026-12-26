//! TLS for Ritsu byte streams. rustls does all protocol and cryptographic
//! work. This crate only moves its records over a [`Transport`].
//!
//! See [`TlsStream`] for the exact buffering and cancellation guarantees.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use rustls;

#[cfg(any(feature = "aws-lc-rs", feature = "ring"))]
mod config;
mod handshake;
#[cfg(feature = "http")]
pub mod http;
mod stream;
mod transport;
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
pub use stream::{TlsReadHalf, TlsStream, TlsWriteHalf};
pub use transport::{Transport, Unsplit, UnsplitHalf};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
