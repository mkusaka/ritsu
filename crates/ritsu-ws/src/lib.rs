//! WebSocket (RFC 6455) for Ritsu byte streams.
//!
//! [`WebSocket`] runs over any stream with [`AsyncRead`](ritsu::io::AsyncRead)
//! and [`AsyncWrite`](ritsu::io::AsyncWrite). Create one with [`accept`],
//! [`connect`], or [`WebSocket::new`] after another component did the upgrade.
//!
//! [`frame`] is a codec without I/O. [`handshake`] turns request headers into
//! a response and checks the response on the client.
//!
//! Relay two accepted sockets until either direction ends. Poll both
//! receivers: dropping one cuts off its connection. This simple relay drops
//! the other direction on exit, even if a send is still in progress.
//!
//! ```
//! use ritsu::io::TcpStream;
//! use ritsu_ws::{Error, WebSocket};
//!
//! async fn relay(a: WebSocket<TcpStream>, b: WebSocket<TcpStream>) -> Result<(), Error> {
//!     let (mut ar, mut aw) = a.into_split(TcpStream::into_split);
//!     let (mut br, mut bw) = b.into_split(TcpStream::into_split);
//!     let forward = async {
//!         while let Some(msg) = ar.recv().await? { bw.send(&msg).await?; }
//!         Ok(())
//!     };
//!     let reverse = async {
//!         while let Some(msg) = br.recv().await? { aw.send(&msg).await?; }
//!         Ok(())
//!     };
//!     ritsu::future::race(forward, reverse).await
//! }
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod connection;
mod error;
pub mod frame;
pub mod handshake;
mod head;
#[cfg(feature = "http")]
pub mod http;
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
