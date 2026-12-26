//! HTTP/1.1 over Ritsu byte streams.
//!
//! [proto] is a pure incremental parser and encoder without I/O.
//! [ServerConnection] serves one stream of any type implementing
//! [AsyncRead](ritsu::io::AsyncRead) and [AsyncWrite](ritsu::io::AsyncWrite). [serve]
//! runs one per accepted TCP connection.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod error;
pub mod proto;
mod serve;
mod server;
mod transport;

pub use error::Error;
pub use serve::{serve, serve_with, ServeConfig, ServeReport};
pub use server::{Exchange, Response, ServerConfig, ServerConnection};
