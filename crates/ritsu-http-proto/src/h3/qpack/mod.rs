//! RFC 9204 with zero dynamic capacity and zero blocked streams.
//! No HTTP validation or I/O. The caller marks sensitive fields before encoding.
mod decode;
mod encode;
#[cfg(test)]
mod exercise;
mod line;
mod number;
mod stream;
mod table;
#[cfg(test)]
mod tests;
mod types;

use crate::h2::hpack::{self, bounds};
pub use crate::h2::hpack::{Block, Field};
pub use stream::Instructions;
pub use types::Error;

/// Decode one complete field section. No state changes on failure.
pub fn decode(kind: Block, input: &[u8]) -> Result<Vec<Field>, Error> {
    decode::decode(&table::STATIC, kind.limit(), input, &expand)
}

fn expand(data: &[u8], room: usize) -> Result<Vec<u8>, Error> {
    let mut scratch = [0; 8192];
    let output = scratch.get_mut(..room).ok_or(Error::Limit)?;
    let n = hpack::huffman::decode(data, output).map_err(|e| match e {
        hpack::Error::Compression => Error::DecompressionFailed,
        hpack::Error::Limit => Error::Limit,
    })?;
    Ok(output.get(..n).ok_or(Error::Limit)?.to_vec())
}

/// Encode a complete field section. Only exact, unmarked pairs use an
/// indexed representation; marked fields always use a literal with N set.
pub fn encode(kind: Block, fields: &[Field]) -> Result<Vec<u8>, Error> {
    encode::encode(&table::STATIC, kind.limit(), fields)
}
