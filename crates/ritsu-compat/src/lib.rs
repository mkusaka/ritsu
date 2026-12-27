//! Adapters between Ritsu streams and other async ecosystems. Every
//! integration is behind a feature of the same name, and none is on by default.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(any(feature = "futures-io", feature = "hyper", feature = "tokio-io"))]
mod compat;
#[cfg(feature = "futures-io")]
mod futures_io;
#[cfg(feature = "hyper")]
mod hyper;
#[cfg(feature = "tokio-io")]
mod tokio_io;

#[cfg(any(feature = "futures-io", feature = "hyper", feature = "tokio-io"))]
pub use compat::Compat;
#[cfg(feature = "futures-io")]
pub use futures_io::FromFutures;
#[cfg(feature = "hyper")]
pub use hyper::{HyperExecutor, HyperTimer};
#[cfg(feature = "tokio-io")]
pub use tokio_io::FromTokio;
