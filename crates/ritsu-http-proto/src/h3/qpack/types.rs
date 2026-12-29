#[cfg(verus_only)]
use vstd::prelude::*;

/// Connection errors (RFC 9204 §6), or a local resource limit.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum Error {
    /// Invalid field section.
    DecompressionFailed = 0x200,
    /// Illegal instruction from the peer's encoder.
    EncoderStream = 0x201,
    /// Illegal instruction from the peer's decoder.
    DecoderStream = 0x202,
    /// Field section exceeds local policy (H3_EXCESSIVE_LOAD).
    Limit = 0x107,
}
