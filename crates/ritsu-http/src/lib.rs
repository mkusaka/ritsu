//! HTTP/1.1 over Ritsu byte streams.
//!
//! [proto] is a pure incremental parser and encoder without I/O.
//! [ServerConnection] serves one stream of any type implementing
//! [AsyncRead](ritsu::io::AsyncRead) and [AsyncWrite](ritsu::io::AsyncWrite). [serve]
//! runs one per accepted TCP connection.
//! [ClientConnection] and [Client] are the client side.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod body;
mod client;
mod duplex;
mod error;
#[cfg(any(test, feature = "unstable-h2"))]
mod h2;
#[cfg(feature = "scripted-peer")]
pub use h2::scripted_peer;
mod monitor;
mod pool;
pub mod proto;
#[cfg(feature = "unstable-h2")]
#[path = "h2/api.rs"]
pub mod requests;
mod serve;
mod server;
mod server_input;
mod server_steps;
mod transport;
mod upgrade;
mod url;

pub use body::Body;
pub use client::{ClientConnection, ConnectionConfig};
pub use error::Error;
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
