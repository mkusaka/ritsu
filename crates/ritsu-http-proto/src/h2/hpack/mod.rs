//! Bounded HPACK for complete field blocks (RFC 7541). No HTTP validation,
//! framing or I/O. Drive one decoder in wire order, including refused streams.
mod bits;
mod bounds;
#[cfg(test)]
mod codes;
mod decode;
mod encode;
mod huffman;
mod tables;
#[cfg(test)]
mod tests;

pub use bits::Error;
#[cfg(test)]
use bounds::integer;
pub use bounds::Field;
pub use decode::{Block, Decoder};
pub use encode::encode;
use tables::STATIC;

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Decode through END_HEADERS. On any error earlier insertions may already
    /// have taken effect; all further calls return the same error. Synchronous:
    /// there is no partial result to cancel or resume.
    pub fn decode(&mut self, block: Block, input: &[u8]) -> Result<Vec<Field>, Error> {
        self.block(block, input, &STATIC, &huffman::TREE)
    }
}
