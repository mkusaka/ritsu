//! TLS for Ritsu byte streams. rustls does all protocol and cryptographic
//! work. This crate only moves its records over a [`Transport`].
//!
//! See [`TlsStream`] for the exact buffering and cancellation guarantees.
//! Enable `http` for `ritsu_tls::http::HttpsConnector` and its batch example.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(all(
    any(feature = "webpki-roots", feature = "platform-verifier"),
    not(any(feature = "aws-lc-rs", feature = "ring"))
))]
compile_error!("webpki-roots and platform-verifier need the feature aws-lc-rs or ring");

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

#[cfg(all(doctest, any(feature = "aws-lc-rs", feature = "ring")))]
#[doc = include_str!("../../../docs/serve-both.md")]
struct DualProtocolGuide;
