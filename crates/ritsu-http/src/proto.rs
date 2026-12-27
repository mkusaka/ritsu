//! HTTP/1.1 messages without I/O. Nothing here waits.
//!
//! Parsers accept input split at any position and give the same result as
//! for one contiguous slice. They are deliberately stricter than RFC 9112
//! allows wherever two implementations could disagree about a boundary.
//!
//! The code is in the crate `ritsu-http-proto`, which `ritsu-ws` uses too. It has
//! a few more functions that only these two need.
pub use ritsu_http_proto::{
    encode_chunk, encode_interim, encode_last_chunk, encode_request, encode_response, http_date,
    response_framing, BodyDecoder, BodyEvent, BodyLength, ChunkedDecoder, ExtensionMethod, Framing,
    Headers, InvalidHeader, Limits, Method, ParseError, RequestHead, RequestParser, ResponseHead,
    ResponseParser, Status, Version,
};
