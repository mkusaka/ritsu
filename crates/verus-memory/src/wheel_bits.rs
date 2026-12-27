#[cfg_attr(verus_only, verus_spec(r =>
    requires bits > 0,
    ensures r.0 < 64, r.0 == u64_trailing_zeros(bits), r.1 == (bits & sub(bits, 1u64)),
))]
fn take_low(bits: u64) -> (usize, u64) {
    #[cfg(verus_only)]
    proof! {
        axiom_u64_trailing_zeros(bits);
    }
    (bits.trailing_zeros() as usize, bits & (bits - 1))
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires lo < 64, 0 < hi <= 64,
    ensures ({
        let selected = bits & (u64::MAX << lo) & (u64::MAX >> (64 - hi));
        out.is_none() == (selected == 0) &&
            (out.is_some() ==> out.unwrap() < 64 && out.unwrap() == u64_trailing_zeros(selected))
    }),
))]
fn first_bit(bits: u64, lo: usize, hi: usize) -> Option<usize> {
    let selected = mask(bits, lo, hi);
    if selected == 0 {
        None
    } else {
        Some(take_low(selected).0)
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires lo < 64, 0 < hi <= 64,
    ensures r == *old(occupied) & (u64::MAX << lo) & (u64::MAX >> (64 - hi)),
        *final(occupied) == *old(occupied) ^ r,
))]
fn take_range(occupied: &mut u64, lo: usize, hi: usize) -> u64 {
    let bits = mask(*occupied, lo, hi);
    *occupied ^= bits;
    bits
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires bit < 64,
    ensures r == if live { bits | (1u64 << bit) } else { bits & !(1u64 << bit) },
))]
fn mark(bits: u64, bit: usize, live: bool) -> u64 {
    if live {
        bits | (1u64 << bit)
    } else {
        bits & !(1u64 << bit)
    }
}
