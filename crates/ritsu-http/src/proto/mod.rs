//! Pure HTTP/1.1 framing. Nothing here performs I/O or waits.
//!
//! Parsers accept input split at any position and give the same result as
//! for one contiguous slice. They are deliberately stricter than RFC 9112
//! allows wherever two implementations could disagree about a boundary.
macro_rules! framing {
    ($($item:item)*) => { $($item)* };
}
mod framing;

mod body;
mod date;
mod encode;
mod headers;
mod message;
mod parse;
mod plain;

pub use body::{BodyDecoder, BodyEvent, ChunkedDecoder};
pub use date::http_date;
pub(crate) use encode::encode_dated_response;
pub use encode::{
    encode_chunk, encode_interim, encode_last_chunk, encode_request, encode_response,
};
pub use framing::BodyLength;
pub use headers::{Headers, InvalidHeader};
pub use message::{ExtensionMethod, Method, RequestHead, ResponseHead, Status, Version};
pub use parse::{response_framing, Framing, Limits, ParseError, RequestParser, ResponseParser};

pub(crate) use message::without_query;
pub(crate) use parse::valid_host;
