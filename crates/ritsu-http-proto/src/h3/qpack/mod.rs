//! RFC 9204 with zero dynamic capacity and zero blocked streams.
//! No HTTP validation or I/O. The caller marks sensitive fields before encoding.
#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
mod encode;
#[cfg(all(test, feature = "alloc"))]
mod exercise;
#[cfg(all(kani, feature = "alloc"))]
mod kani_qpack;
#[cfg(feature = "alloc")]
mod line;
#[cfg(feature = "alloc")]
mod number;
mod stream;
mod table;
#[cfg(all(test, feature = "alloc"))]
mod tests;
mod types;

#[cfg(feature = "alloc")]
use crate::h2::hpack::{self, bounds};
#[cfg(feature = "alloc")]
pub use crate::h2::hpack::{Block, Field};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
pub use stream::Instructions;
pub use types::Error;

/// Decode one complete field section. No state changes on failure.
#[cfg(feature = "alloc")]
pub fn decode(kind: Block, input: &[u8]) -> Result<Vec<Field>, Error> {
    decode::decode(&table::STATIC, kind.limit(), input, &expand)
}

#[cfg(feature = "alloc")]
fn expand(data: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    hpack::expand(data, output).map_err(|e| match e {
        hpack::Error::Compression => Error::DecompressionFailed,
        hpack::Error::Limit => Error::Limit,
    })
}

/// Encode a complete field section. Only exact, unmarked pairs use an
/// indexed representation; marked fields always use a literal with N set.
#[cfg(feature = "alloc")]
pub fn encode(kind: Block, fields: &[Field]) -> Result<Vec<u8>, Error> {
    encode::encode(&table::STATIC, kind.limit(), fields)
}
