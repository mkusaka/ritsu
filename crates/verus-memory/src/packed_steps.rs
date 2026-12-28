// Replace a ticket and the count byte together. Clear the old lane so
// even noncanonical snapshots refine the reference byte-array steps.
// The proof root supplies `stamp` and `shift`, see proofs/support/packed_word.rs.
#[cfg_attr(verus_only, verus_spec(out => ensures
    out.1 == (word >> 56 < 7 && id < 128),
    !out.1 ==> out.0 == word,
    out.1 ==> out.0 == stamp(word, if local { (id + 128) as u8 } else { id }),
))]
fn push_word(word: u64, id: u8, local: bool) -> (u64, bool) {
    let len = word >> 56;
    if len >= 7 || id >= 128 {
        (word, false)
    } else {
        let ticket = if local { id + 128 } else { id };
        let shift = len * 8;
        let next = (word & 0x00ff_ffff_ffff_ffff & !(255u64 << shift)) | ((ticket as u64) << shift);
        (next | ((len + 1) << 56), true)
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.1.is_none() == (word >> 56 == 0 || word >> 56 == 8),
    out.1.is_none() ==> out.0 == word,
    out.1.is_some() ==> out.0 == shift(word) && out.1 == Some((word & 127) as u8),
))]
fn pop_word(word: u64) -> (u64, Option<u8>) {
    let len = word >> 56;
    if len == 0 || len == 8 {
        (word, None)
    } else {
        let next = ((word >> 8) & 0x0000_ffff_ffff_ffff) | ((len - 1) << 56);
        (next, Some((word & 127) as u8))
    }
}
