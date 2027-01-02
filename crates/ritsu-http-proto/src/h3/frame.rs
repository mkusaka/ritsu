//! Stateless wire codec. Stream placement and FIN are checked separately.
#[cfg(all(kani, feature = "alloc"))]
#[path = "kani_frame_limit.rs"]
mod kani_frame_limit;
use super::{settings, varint, Error};
#[cfg(verus_only)]
use crate::*;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

/// One complete frame, borrowing bytes from the input.
#[cfg_attr(verus_only, verus_verify)]
#[derive(PartialEq, Eq)]
pub struct Frame<'a> {
    /// Wire type, including unknown extensions.
    pub kind: u64,
    /// Exactly the declared payload, excluding both header integers.
    pub payload: &'a [u8],
    /// Identifier for CANCEL_PUSH, GOAWAY and MAX_PUSH_ID; for SETTINGS,
    /// the peer's optional maximum field section size.
    pub parameter: Option<u64>,
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == header(kind, len as int), no_unwind))]
fn check(kind: u64, len: u64) -> Result<(), Error> {
    match kind {
        2 | 5 | 6 | 8 | 9 => Err(Error::Unexpected),
        _ if matches!(kind, 3 | 7 | 13) && (len == 0 || len > 8) => Err(Error::Frame),
        1 if len > 65_536 => Err(Error::ExcessiveLoad),
        4 if len > 1024 => Err(Error::ExcessiveLoad),
        _ if len > 1_048_576 => Err(Error::ExcessiveLoad),
        _ => Ok(()),
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == fields(kind, body@), no_unwind))]
fn validate(kind: u64, body: &[u8]) -> Result<Option<u64>, Error> {
    match kind {
        4 => settings::parse(body),
        3 | 7 | 13 => {
            let Some((id, rest)) = varint::decode(body) else {
                return Err(Error::Frame);
            };
            if !rest.is_empty() {
                return Err(Error::Frame);
            }
            Ok(Some(id))
        }
        _ => Ok(None),
    }
}

/// Return the first frame and unread suffix, or `Ok(None)` to retry with
/// the same prefix and more bytes. Retain at most 1 MiB plus 16 header bytes.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures decoded(r) == packet(input@),
        r == Ok(None) ==> input.len() < 1048592,
        r.is_ok() && r.unwrap().is_some() ==> ({ let f = r.unwrap().unwrap();
            &&& f.1.len() < input.len()
            &&& f.1@ == input@.skip(input.len() - f.1.len())
            &&& f.0.payload.len() <= 1048576
        }),
    no_unwind
))]
pub fn decode(input: &[u8]) -> Result<Option<(Frame<'_>, &[u8])>, Error> {
    let Some((kind, after_type)) = varint::decode(input) else {
        return Ok(None);
    };
    let Some((len, rest)) = varint::decode(after_type) else {
        return Ok(None);
    };
    match check(kind, len) {
        Ok(()) => (),
        Err(e) => return Err(e),
    }
    let n = len as usize;
    if rest.len() < n {
        return Ok(None);
    }
    let (payload, tail) = rest.split_at(n);
    #[cfg(verus_only)]
    proof! { assert(rest@.skip(n as int) =~= input@.skip(input.len() - rest.len() + n)); }
    match validate(kind, payload) {
        Ok(parameter) => {
            let frame = Frame {
                kind,
                payload,
                parameter,
            };
            Ok(Some((frame, tail)))
        }
        Err(e) => Err(e),
    }
}

/// Encode one structurally valid frame, not a stream. HEADERS are opaque
/// field sections; the caller supplies the appropriate QPACK bytes.
#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Ok(bytes) => legal(kind, body@) && bytes@ == emitted(kind,body@) && bytes.len() <= 1048592,
        Err(_) => !legal(kind, body@),
    },
))]
pub fn encode(kind: u64, body: &[u8]) -> Result<Vec<u8>, Error> {
    if kind > varint::MAX {
        return Err(Error::Frame);
    }
    check(kind, body.len() as u64)?;
    validate(kind, body)?;
    let mut bytes = Vec::new();
    varint::encode(&mut bytes, kind);
    varint::encode(&mut bytes, body.len() as u64);
    #[cfg(verus_only)]
    proof! { assert(bytes.len() + body.len() <= 1048592 < isize::MAX); }
    bytes.extend_from_slice(body);
    #[cfg(verus_only)]
    proof! { assert(bytes@ =~= emitted(kind,body@)); }
    Ok(bytes)
}
