//! Bounded HPACK for complete field blocks (RFC 7541). No HTTP validation,
//! framing or I/O. Drive one decoder in wire order, including refused streams.
mod bits;
pub(crate) mod bounds;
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
use tables::STATIC;

/// Encode a complete block with static references and raw strings only.
/// Never index marked fields, authorization, proxy-authorization, cookie or
/// set-cookie. No connection state changes, even if the result is discarded.
pub fn encode(block: Block, fields: &[Field]) -> Result<Vec<u8>, Error> {
    encode::encode(block, fields, &STATIC, |name| {
        [
            "authorization",
            "proxy-authorization",
            "cookie",
            "set-cookie",
        ]
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(protected.as_bytes()))
    })
}

#[cfg(feature = "unstable-h3")]
pub(crate) fn expand(input: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    bits::decode(&huffman::TREE, input, output)
}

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
