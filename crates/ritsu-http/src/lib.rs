//! HTTP/1.1 over Ritsu byte streams, with an opt-in `unstable-h2` server.
//!
//! [proto] is a pure incremental parser and encoder without I/O.
//! [ServerConnection] serves one stream of any type implementing
//! [AsyncRead](ritsu::io::AsyncRead) and [AsyncWrite](ritsu::io::AsyncWrite). [serve]
//! runs one per accepted TCP connection.
//! [ClientConnection] and [Client] are the client side. For HTTPS enable
//! `ritsu-tls`'s `http` feature and use `ritsu_tls::http::HttpsConnector`.
//!
//! Set `config.max_connections` on a mutable [ServeConfig] before calling
//! [serve]. Bound application work separately from reading and writing.
//! Here a timeout sends a JSON error but does not stop an admitted job.
//!
//! ```
//! use ritsu::{blocking, io::TcpStream, time::timeout};
//! use ritsu_http::{proto::Status, Error, Exchange, Response};
//! use std::time::Duration;
//!
//! async fn size(mut ex: Exchange<TcpStream>) -> Result<(), Error> {
//!     let job = blocking::spawn(|| std::fs::metadata("index.html"));
//!     let (status, body) = match timeout(Duration::from_secs(1), job).await {
//!         Ok(Ok(Ok(m))) => (Status::OK, format!(r#"{{"bytes":{}}}"#, m.len())),
//!         Err(_) => (Status::GATEWAY_TIMEOUT, r#"{"timeout":true}"#.into()),
//!         _ => (Status::INTERNAL_SERVER_ERROR, "{}".into()),
//!     };
//!     ex.respond(Response::json_bytes(status, body)).await
//! }
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod body;
mod client;
mod duplex;
mod error;
#[cfg(any(test, feature = "unstable-h2"))]
#[cfg_attr(
    not(any(test, feature = "scripted-peer")),
    deny(
        clippy::cast_sign_loss,
        clippy::string_slice,
        clippy::expect_used,
        clippy::panic
    )
)]
mod h2;
mod handlers;
#[cfg(feature = "scripted-peer")]
pub use h2::scripted_peer;
mod monitor;
mod pool;
pub mod proto;
#[cfg(feature = "unstable-h2")]
#[path = "h2/api.rs"]
pub mod requests;
mod seat_steps;
mod serve;
mod server;
mod server_input;
mod server_steps;
mod transport;
mod upgrade;
mod url;

pub use body::Body;
pub use client::{ClientConnection, ConnectionConfig};
pub use error::{Error, Phase};
pub use handlers::{HandlerId, HandlerStream};
pub use monitor::{Event, Events, Monitor, Stage, Stats};
pub use pool::{Client, ClientConfig, ClientResponse, Connect, TcpConnector};
pub use serve::{serve, serve_with, ServeConfig, ServeReport};
pub use server::{BodyRate, Exchange, Response, ServerConfig, ServerConnection};
pub use upgrade::{Upgrade, Upgraded};
pub use url::{InvalidUrl, Origin, Scheme, Url};

/// Compiles the example in the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
