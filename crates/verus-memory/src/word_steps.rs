// A plain FIFO uses all eight ticket bits. Reconstitute the high bit
// through the shared insertion step. The caller reads byte zero from
// the winning pre-state, including the high bit, on a successful pop.
// The proof root supplies `stamp` and `shift`.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == if word >> 56 < 7 { stamp(word, ticket) } else { word }))]
fn send_byte(word: u64, ticket: u8) -> u64 {
    #[cfg(verus_only)]
    proof! {
        assert(ticket & 127u8 < 128u8 && (if ticket >= 128u8 { (ticket & 127u8) + 128 } else { (ticket & 127u8) as int }) == ticket)
            by(bit_vector);
    }
    push_word(word, ticket & 127, ticket >= 128).0
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == if word >> 56 == 0 || word >> 56 == 8 { word } else { shift(word) }))]
fn receive_byte(word: u64) -> u64 {
    pop_word(word).0
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == word | (1u64 << 59)))]
fn close_word(word: u64) -> u64 {
    word | (1u64 << 59)
}
