//! Bounded HPACK for complete field blocks (RFC 7541). No HTTP validation,
//! framing or I/O. Drive one decoder in wire order, including refused streams.
mod bits;
#[cfg(feature = "alloc")]
pub(crate) mod bounds;
#[cfg(any(test, kani))]
mod codes;
#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
mod encode;
mod huffman;
#[cfg(all(kani, feature = "alloc"))]
mod kani_hpack;
mod tables;
#[cfg(all(test, feature = "alloc"))]
mod tests;

#[cfg(feature = "alloc")]
use crate::packed;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
pub use bits::Error;
#[cfg(all(test, feature = "alloc"))]
use bounds::integer;
#[cfg(feature = "alloc")]
pub use bounds::Field;
#[cfg(feature = "alloc")]
pub use decode::{Block, Decoder};
#[cfg(feature = "alloc")]
use tables::STATIC;

/// Encode a complete block with static references and raw strings only.
/// Never index marked fields, authorization, proxy-authorization, cookie or
/// set-cookie. No connection state changes, even if the result is discarded.
#[cfg(feature = "alloc")]
pub fn encode(block: Block, fields: &[Field]) -> Result<Vec<u8>, Error> {
    encode::encode(block, fields, &STATIC)
}

#[cfg(feature = "unstable-h3")]
pub(crate) fn expand(input: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    bits::decode(&huffman::TREE, input, output)
}

#[cfg(feature = "alloc")]
impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "alloc")]
impl Decoder {
    pub(super) fn exhausted(&self) -> bool {
        matches!(self.failure, Some(Error::Limit))
    }

    /// Decode through END_HEADERS. On any error earlier insertions may already
    /// have taken effect; all further calls return the same error. Synchronous:
    /// there is no partial result to cancel or resume.
    pub fn decode(&mut self, block: Block, input: &[u8]) -> Result<Vec<Field>, Error> {
        let list = self.packed(block, input)?;
        Ok((0..list.len())
            .map(|i| {
                let (name, value, sensitive) = list.get(i);
                Field {
                    name: name.to_vec(),
                    value: value.to_vec(),
                    sensitive,
                }
            })
            .collect())
    }

    pub(super) fn packed(&mut self, block: Block, input: &[u8]) -> Result<&bounds::Arena, Error> {
        self.scratch = self.block(block, input, &STATIC, &huffman::TREE)?;
        Ok(&self.scratch)
    }
}
