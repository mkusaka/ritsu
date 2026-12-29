//! Bounded HPACK for complete field blocks (RFC 7541). No HTTP validation,
//! framing or I/O. Drive one decoder in wire order, including refused streams.
pub(crate) mod bounds;
#[cfg(test)]
mod codes;
mod encode;
pub(crate) mod huffman;
#[cfg(test)]
mod tests;

pub use encode::encode;
mod tables;

pub use bounds::Field;
use bounds::{append, evict, insert, integer, slot, Slot};
use tables::STATIC;

/// The block's role selects its decoded size budget.
#[derive(Clone, Copy)]
pub enum Block {
    /// Request or response head, up to 64 KiB including field overhead.
    Head,
    /// Trailing fields, up to 8 KiB including field overhead.
    Trailers,
}

impl Block {
    pub(crate) fn limit(self) -> usize {
        match self {
            Self::Head => 65536,
            Self::Trailers => 8192,
        }
    }
}

/// A decode failure is terminal for the connection, even on a refused stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Malformed representation or illegal table operation (COMPRESSION_ERROR).
    Compression,
    /// The field block exceeds local policy (ENHANCE_YOUR_CALM).
    Limit,
}

/// Connection-local decoding context. The advertised table maximum is fixed
/// at 4096 bytes; the peer may select a smaller size at a block boundary.
pub struct Decoder {
    entries: Vec<Field>,
    used: usize,
    limit: usize,
    failure: Option<Error>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            used: 0,
            limit: 4096,
            failure: None,
        }
    }
}

impl Decoder {
    /// Decode through END_HEADERS. On any error earlier insertions may already
    /// have taken effect; all further calls return the same error. Synchronous:
    /// there is no partial result to cancel or resume.
    pub fn decode(&mut self, block: Block, input: &[u8]) -> Result<Vec<Field>, Error> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.fields(block, input);
        self.failure = result.as_ref().err().copied();
        result
    }

    fn fields(&mut self, block: Block, mut input: &[u8]) -> Result<Vec<Field>, Error> {
        if input.len() > 65536 {
            return Err(Error::Limit);
        }
        let mut updates = 0;
        while input.first().is_some_and(|b| b & 0xe0 == 0x20) {
            let limit = number(&mut input, 31)?;
            if limit > 4096 || updates == 2 || (updates == 1 && limit < self.limit) {
                return Err(Error::Compression);
            }
            evict(&mut self.entries, &mut self.used, limit);
            self.limit = limit;
            updates += 1;
        }
        let mut fields = Vec::new();
        let mut used = 0;
        let mut scratch = [0; 8192];
        while let Some(&tag) = input.first() {
            if tag & 0xe0 == 0x20 {
                return Err(Error::Compression);
            }
            let left = block.limit() - used;
            if fields.len() >= 100 || left < 32 {
                return Err(Error::Limit);
            }
            let room = (left - 32).min(scratch.len());
            let indexed = tag >= 128;
            let add = (64..128).contains(&tag);
            let never = tag & 0xf0 == 0x10;
            let (name, value) = if indexed {
                self.get(number(&mut input, 127)?)?
            } else {
                let index = number(&mut input, if add { 63 } else { 15 })?;
                let (name, rest) = if index == 0 {
                    string(&mut input, &mut scratch[..room])?
                } else {
                    let name = self.get(index)?.0;
                    let remaining = room.checked_sub(name.len()).ok_or(Error::Limit)?;
                    (name, &mut scratch[..remaining])
                };
                (name, string(&mut input, rest)?.0)
            };
            if !append(&mut fields, &mut used, block.limit(), name, value, never) {
                return Err(Error::Limit);
            }
            if add {
                // The name may refer to an entry this insertion will evict.
                insert(
                    &mut self.entries,
                    &mut self.used,
                    self.limit,
                    fields.last().unwrap(),
                );
            }
        }
        Ok(fields)
    }

    fn get(&self, index: usize) -> Result<(&[u8], &[u8]), Error> {
        match slot(index, self.entries.len()).ok_or(Error::Compression)? {
            Slot::Static(i) => Ok(STATIC[i]),
            Slot::Dynamic(i) => {
                let field = &self.entries[i];
                Ok((&field.name, &field.value))
            }
        }
    }
}

fn number(input: &mut &[u8], mask: u8) -> Result<usize, Error> {
    let (n, len) = integer(input, mask).ok_or(Error::Compression)?;
    *input = &input[len..];
    Ok(n)
}

// Raw strings borrow the input. Both forms debit decoded space before
// proceeding to the next string, without allocating for an untrusted length.
fn string<'a, 'wire: 'a>(
    input: &mut &'wire [u8],
    room: &'a mut [u8],
) -> Result<(&'a [u8], &'a mut [u8]), Error> {
    let compressed = input.first().ok_or(Error::Compression)? & 128 != 0;
    let len = number(input, 127)?;
    let (data, rest) = input.split_at_checked(len).ok_or(Error::Compression)?;
    *input = rest;
    if compressed {
        let written = huffman::decode(data, room)?;
        let (decoded, free) = room.split_at_mut(written);
        Ok((decoded, free))
    } else {
        Ok((data, room.get_mut(len..).ok_or(Error::Limit)?))
    }
}
