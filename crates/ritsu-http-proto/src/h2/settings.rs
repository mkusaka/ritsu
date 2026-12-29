//! RFC 9113 §6.5. The sender's constraints are directional: a peer frame
//! limit constrains our output, never our input.
use super::frame::Error;

#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const INITIAL: usize = 16_384;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const MAX: usize = 0xff_ffff;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const ENTRIES: usize = 32;

/// Effective client settings. An absent bound means no advertised limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(verus_only, verus_verify)]
pub struct Peer {
    /// HPACK encoder table ceiling, not a request to allocate.
    pub header_table_size: u32,
    /// Whether pushes are permitted (this server never pushes).
    pub enable_push: bool,
    /// Concurrent server-initiated streams.
    pub max_concurrent_streams: Option<u32>,
    /// Initial send credit for each stream.
    pub initial_window_size: u32,
    /// Maximum outgoing payload in bytes.
    pub max_frame_size: usize,
    /// Advisory limit on uncompressed fields.
    pub max_header_list_size: Option<u32>,
    /// RFC 9218 §2.1, fixed after the initial settings.
    pub no_rfc7540_priorities: bool,
}

impl Default for Peer {
    fn default() -> Self {
        initial_peer()
    }
}

#[cfg_attr(verus_only, verus_spec(p => ensures p.max_frame_size == 16384,
    p.initial_window_size == 65535, p.header_table_size == 4096, p.enable_push,
    !p.no_rfc7540_priorities, p.max_concurrent_streams.is_none(), p.max_header_list_size.is_none(),
))]
pub(super) fn initial_peer() -> Peer {
    Peer {
        header_table_size: 4096,
        enable_push: true,
        max_concurrent_streams: None,
        initial_window_size: 65535,
        max_frame_size: INITIAL,
        max_header_list_size: None,
        no_rfc7540_priorities: false,
    }
}

/// One validated SETTINGS payload. Replay every entry, including duplicates,
/// before scheduling its ACK. In particular, apply each change to active
/// stream windows, checking for overflow at every intermediate value.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub struct Changes<'a> {
    /// State immediately before this frame.
    pub before: Peer,
    pub(super) raw: &'a [u8],
}

impl Changes<'_> {
    /// Identifier and value pairs in wire order. Ignore unrecognized IDs.
    pub fn entries(&self) -> impl Iterator<Item = (u16, u32)> + '_ {
        self.raw.as_chunks::<6>().0.iter().map(|b| entry(b))
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires b.len() >= 6,
    ensures r == crate::pair(b@),
))]
fn entry(b: &[u8]) -> (u16, u32) {
    (
        b[0] as u16 * 256 + b[1] as u16,
        b[2] as u32 * 16777216 + b[3] as u32 * 65536 + b[4] as u32 * 256 + b[5] as u32,
    )
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires raw.len() % 6 == 0,
    ensures 16384 <= old(peer).max_frame_size <= 16777215 ==> 16384 <= final(peer).max_frame_size <= 16777215,
    ({
        let result = crate::ordered(*old(peer), !first, raw@);
        &&& r.is_ok() == result.is_ok()
        &&& r.is_ok() ==> *final(peer) == result.unwrap() && r.unwrap().before == *old(peer) && r.unwrap().raw@ == raw@
        &&& r.is_err() ==> *final(peer) == *old(peer) && r.unwrap_err() == result.unwrap_err()
    }),
))]
pub(super) fn apply<'a>(peer: &mut Peer, raw: &'a [u8], first: bool) -> Result<Changes<'a>, Error> {
    let changes = Changes { before: *peer, raw };
    let mut next = *peer;
    let mut fixed = !first;
    let mut rest = raw;
    #[cfg_attr(verus_only, verus_spec(
        invariant rest.len() % 6 == 0,
            16384 <= old(peer).max_frame_size <= 16777215 ==> 16384 <= next.max_frame_size <= 16777215,
            *peer == *old(peer), changes.before == *old(peer), changes.raw@ == raw@,
            crate::ordered(*old(peer), !first, raw@) == crate::ordered(next, fixed, rest@),
        decreases rest.len(),
    ))]
    while rest.len() >= 6 {
        #[cfg(verus_only)]
        proof! { reveal_with_fuel(crate::ordered, 2); }
        let (id, value) = entry(rest);
        rest = &rest[6..];
        match id {
            1 => next.header_table_size = value,
            _ if matches!(id, 2 | 9) && value > 1 => return Err(Error::Protocol),
            2 => next.enable_push = value == 1,
            3 => next.max_concurrent_streams = Some(value),
            4 if value > 0x7fff_ffff => return Err(Error::FlowControl),
            4 => next.initial_window_size = value,
            5 if !(INITIAL..=MAX).contains(&(value as usize)) => return Err(Error::Protocol),
            5 => next.max_frame_size = value as usize,
            6 => next.max_header_list_size = Some(value),
            9 if fixed && next.no_rfc7540_priorities != (value == 1) => {
                return Err(Error::Protocol)
            }
            9 => {
                next.no_rfc7540_priorities = value == 1;
                fixed = true;
            }
            _ => (),
        }
    }
    *peer = next;
    Ok(changes)
}
