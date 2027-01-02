//! HTTP/1.1 messages without I/O. Nothing here waits or needs a runtime.
//!
//! This is `ritsu_http::proto`, in a crate of its own so that `ritsu-ws` reads
//! heads with the same parser. Use it from there.
//!
//! Parsers accept input split at any position and give the same result as
//! for one contiguous slice. They are deliberately stricter than RFC 9112
//! allows wherever two implementations could disagree about a boundary.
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

macro_rules! framing {
    ($($item:item)*) => { $($item)* };
}
mod framing;

mod body;
mod collect;
mod compact;
mod date;
mod declared;
mod encode;
mod extensions;
mod field_line;
/// Only with the feature `unstable-h2`, and not covered by a version.
#[cfg(feature = "unstable-h2")]
pub mod h2;
#[cfg(feature = "unstable-h3")]
pub mod h3;
mod headers;
#[cfg(all(kani, feature = "unstable-h3"))]
mod kani_http;
mod message;
mod outgoing;
mod packed;
mod parse;
mod plain;
mod scan;

pub use body::{BodyDecoder, BodyEvent, ChunkedDecoder};
pub use date::{http_date, write_date};
pub use encode::{
    encode_chunk, encode_dated_response, encode_interim, encode_last_chunk, encode_request,
    encode_response,
};
pub use framing::BodyLength;
pub use headers::{is_token, Headers, InvalidHeader};
pub use message::{
    split_absolute, target_path, valid_target, without_query, ExtensionMethod, Method, RequestHead,
    ResponseHead, Status, Version,
};
pub use parse::{
    response_framing, valid_host, Framing, Limits, ParseError, RequestParser, ResponseParser,
};

impl From<InvalidHeader> for ParseError {
    fn from(error: InvalidHeader) -> Self {
        match error {
            InvalidHeader::Name => Self::InvalidHeaderName,
            InvalidHeader::Value => Self::InvalidHeaderValue,
        }
    }
}
