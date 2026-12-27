//! The limits of one submission queue entry.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Whether the kernel interface can express this offset and length.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out <==> (offset <= i64::MAX && len <= i32::MAX),
))]
pub fn supported(offset: u64, len: usize) -> bool {
    offset <= i64::MAX as u64 && len <= i32::MAX as usize
}

/// The fields of a read or write entry.
#[cfg_attr(verus_only, verus_verify)]
pub struct EntryPlan {
    pub base: *mut u8,
    pub len: u32,
    pub offset: u64,
    pub token: u64,
    pub write: bool,
}

/// Fill in an entry. Returns None for an empty transfer, an unsupported range or
/// the token that is reserved for draining.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.is_some() <==> (0<len <= i32::MAX && offset <= i64::MAX && token != u64::MAX),
        out.is_some() ==> {
            let e=out.unwrap();
            &&& e.base == base
            &&& e.len == len
            &&& e.offset == offset
            &&& e.token == token
            &&& e.write == write
        },
))]
pub fn plan(base: *mut u8, len: usize, offset: u64, token: u64, write: bool) -> Option<EntryPlan> {
    if len == 0 || !supported(offset, len) || token == u64::MAX {
        None
    } else {
        Some(EntryPlan {
            base,
            len: len as u32,
            offset,
            token,
            write,
        })
    }
}
