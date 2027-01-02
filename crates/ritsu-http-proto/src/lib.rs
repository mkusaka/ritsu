//! HTTP/1.1 messages without I/O. Nothing here waits or needs a runtime.
//!
//! This is `ritsu_http::proto`, in a crate of its own so that `ritsu-ws` reads
//! heads with the same parser. Use it from there.
//!
//! Parsers accept input split at any position and give the same result as
//! for one contiguous slice. They are deliberately stricter than RFC 9112
//! allows wherever two implementations could disagree about a boundary.
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![cfg_attr(
    not(test),
    deny(
        clippy::cast_sign_loss,
        clippy::string_slice,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic
    )
)]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(any(feature = "std", test))]
#[cfg_attr(kani, macro_use)] // Keep Kani's assertion diagnostics in the no_std crate.
extern crate std;

macro_rules! framing {
    ($($item:item)*) => { $($item)* };
}
// Keep checking private wire rules when their owned callers are absent.
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod framing;

#[cfg(feature = "alloc")]
mod body;
#[cfg(feature = "alloc")]
mod collect;
#[cfg(feature = "alloc")]
mod compact;
#[cfg(feature = "std")]
mod date;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod declared;
#[cfg(feature = "alloc")]
mod encode;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod extensions;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod field_line;
/// Only with the feature `unstable-h2`, and not covered by a version.
#[cfg(feature = "unstable-h2")]
pub mod h2;
#[cfg(feature = "unstable-h3")]
pub mod h3;
#[cfg(feature = "alloc")]
mod headers;
#[cfg(all(kani, feature = "alloc", feature = "unstable-h3"))]
mod kani_http;
mod message;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod outgoing;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod packed;
mod parse;
#[cfg(feature = "alloc")]
mod plain;
#[cfg(feature = "alloc")]
mod scan;

#[cfg(feature = "alloc")]
pub use body::{BodyDecoder, BodyEvent, ChunkedDecoder};
#[cfg(feature = "std")]
pub use date::{http_date, write_date};
#[cfg(feature = "std")]
pub use encode::encode_dated_response;
#[cfg(feature = "alloc")]
pub use encode::{
    encode_chunk, encode_interim, encode_last_chunk, encode_request, encode_response,
};
pub use framing::BodyLength;
#[cfg(feature = "alloc")]
pub use headers::{Headers, InvalidHeader};
pub use message::{split_absolute, target_path, Status, Version};
#[cfg(feature = "alloc")]
pub use message::{
    valid_target, without_query, ExtensionMethod, Method, RequestHead, ResponseHead,
};
pub use packed::is_token;
#[cfg(feature = "alloc")]
pub use parse::{response_framing, RequestParser, ResponseParser};
pub use parse::{valid_host, Framing, Limits, ParseError};

#[cfg(feature = "alloc")]
impl From<InvalidHeader> for ParseError {
    fn from(error: InvalidHeader) -> Self {
        match error {
            InvalidHeader::Name => Self::InvalidHeaderName,
            InvalidHeader::Value => Self::InvalidHeaderValue,
        }
    }
}
