//! Experimental HTTP/3 framing and static QPACK without transport (`unstable-h3`).
//! Not a complete HTTP implementation. See `docs/http3-proof.md` for limits.

#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(all(feature = "alloc", feature = "unstable-h3"))]
pub mod fields;
pub mod frame;
#[cfg(feature = "unstable-h3")]
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub mod qpack;
pub mod settings;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub mod streams;
pub mod varint;

/// RFC 9114 application error codes. Only `Message` and `Incomplete` are
/// stream errors here; all other errors terminate the connection.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum Error {
    /// Duplicate critical stream or client push stream.
    StreamCreation = 0x103,
    /// Critical stream ended or was reset.
    ClosedCritical = 0x104,
    /// Frame type not permitted here.
    Unexpected = 0x105,
    /// Malformed or truncated frame.
    Frame = 0x106,
    /// Local resource budget exceeded.
    ExcessiveLoad = 0x107,
    /// Illegal identifier or direction of change.
    Id = 0x108,
    /// Repeated or prohibited setting.
    Settings = 0x109,
    /// The first control frame was not SETTINGS.
    MissingSettings = 0x10a,
    /// Request ended before the initial field section.
    Incomplete = 0x10d,
    /// Malformed request, including a Content-Length mismatch.
    Message = 0x10e,
    /// QPACK field section cannot be decompressed (RFC 9204 §6).
    DecompressionFailed = 0x200,
}

#[cfg_attr(verus_only, verus_verify)]
impl Error {
    /// Whether to terminate the connection rather than just the request.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures r == (self != Error::Message && self != Error::Incomplete),
        no_unwind
    ))]
    pub fn connection(self) -> bool {
        !matches!(self, Self::Message | Self::Incomplete)
    }
}
