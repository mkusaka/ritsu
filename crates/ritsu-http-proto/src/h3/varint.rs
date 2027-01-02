//! QUIC integers (RFC 9000 §16). Accept all four widths, emit the shortest.
#[cfg(verus_only)]
use crate::*;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Largest wire integer, inclusive.
#[cfg_attr(verus_only, verus_verify)]
pub const MAX: u64 = 4_611_686_018_427_387_903;

/// Read one integer and return the untouched suffix. `None` needs more bytes.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.is_some() == ready(input@),
        r.is_some() ==> r.unwrap().0 == value(input@) && r.unwrap().0 <= MAX
            && r.unwrap().1@ == tail(input@) && r.unwrap().1.len() < input.len(),
    no_unwind
))]
pub fn decode(input: &[u8]) -> Option<(u64, &[u8])> {
    if input.is_empty() {
        return None;
    }
    let first = input[0];
    let width = match first / 64 {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => 8,
    };
    if input.len() < width {
        return None;
    }
    let mut n = (first % 64) as u64;
    let mut i = 1;
    #[cfg_attr(verus_only, verus_spec(
        invariant 1 <= i <= width <= 8, width <= input.len(),
            width == span(input@), n == fold(input@.take(i as int)), n < cap(i as int),
        decreases width - i,
    ))]
    while i < width {
        #[cfg(verus_only)]
        proof! {
            cap_bound(i+1);
            assert(input@.take(i+1).drop_last() =~= input@.take(i as int));
            assert(input@.take(i+1).last() == input@[i as int]);
        }
        n = n * 256 + input[i] as u64;
        i += 1;
    }
    #[cfg(verus_only)]
    proof! { cap_bound(i as int); }
    Some((n, input.split_at(i).1))
}

// At most seven nested calls, each emitting one low byte on return.
#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_spec(
    requires 1 <= width <= 8, tag <= 3, n < cap(width as int), old(out).len() + width <= isize::MAX,
    ensures final(out)@ == old(out)@ + digits(n as int, width as int, tag as int),
        final(out).len() == old(out).len() + width,
    decreases width,
))]
fn write(out: &mut Vec<u8>, n: u64, width: u8, tag: u8) {
    if width == 1 {
        out.push(tag * 64 + n as u8);
    } else {
        write(out, n / 256, width - 1, tag);
        out.push((n % 256) as u8);
    }
}

/// Append an integer. Return false without writing above [`MAX`] or if
/// fewer than eight bytes remain in the vector's addressable length.
#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == (n <= MAX && old(out).len() + 8 <= isize::MAX),
        final(out)@ == if ok { old(out)@ + wire(n) } else { old(out)@ },
        final(out).len() <= old(out).len() + 8,
))]
pub fn encode(out: &mut Vec<u8>, n: u64) -> bool {
    #[cfg(verus_only)]
    proof! { reveal_with_fuel(cap, 8); }
    if out.len() > isize::MAX as usize - 8 {
        return false;
    }
    if n < 64 {
        write(out, n, 1, 0);
    } else if n < 16_384 {
        write(out, n, 2, 1);
    } else if n < 1_073_741_824 {
        write(out, n, 4, 2);
    } else if n <= MAX {
        write(out, n, 8, 3);
    } else {
        return false;
    }
    true
}
