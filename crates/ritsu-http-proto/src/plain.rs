//! The part of a line that needs no decision, copied in bulk. The contract is
//! checked with proofs/framing.rs, which shows that the line scanner would do the
//! same byte by byte.
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Append the bytes before the next CR or LF, but no more than fit below the
/// limit, and return their number.
#[cfg_attr(verus_only, verus_spec(count =>
    requires
        old(bytes).len() <= limit,
    ensures
        count <= input.len(),
        final(bytes)@ == old(bytes)@ + input@.take(count as int),
        final(bytes).len() <= limit,
        count < input.len() && final(bytes).len() < limit ==> input@[count as int] == 13 || input@[count as int] == 10,
        forall|j: int| 0 <= j < count ==> #[trigger] input@[j] != 13 && input@[j] != 10,
))]
pub(super) fn copy_plain(bytes: &mut Vec<u8>, input: &[u8], limit: usize) -> usize {
    let room = limit - bytes.len();
    let len = if input.len() < room {
        input.len()
    } else {
        room
    };
    let mut n = 0usize;
    // A block is compared as a whole. Without a way out of the inner loop, the
    // compiler uses wide registers.
    #[cfg_attr(verus_only, verus_spec(
        invariant
            n <= len <= input.len(),
            forall|j: int| 0 <= j < n ==> #[trigger] input@[j] != 13 && input@[j] != 10,
        decreases len - n,
    ))]
    while len - n >= 8 {
        let block = &input[n..n + 8];
        let mut found = false;
        let mut k = 0usize;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                k <= 8,
                n + 8 <= len <= input.len(),
                block@ == input@.subrange(n as int, n + 8),
                !found ==> forall|j: int| n <= j < n + k
                    ==> #[trigger] input@[j] != 13 && input@[j] != 10,
            decreases 8 - k,
        ))]
        while k < 8 {
            #[cfg(verus_only)]
            proof! { assert(block@[k as int] == input@[n + k]); }
            found = found | (block[k] == b'\r') | (block[k] == b'\n');
            k += 1;
        }
        if found {
            break;
        }
        n += 8;
    }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            n <= len <= input.len(),
            forall|j: int| 0 <= j < n ==> #[trigger] input@[j] != 13 && input@[j] != 10,
        decreases len - n,
    ))]
    while n < len && input[n] != b'\r' && input[n] != b'\n' {
        n += 1;
    }
    bytes.extend_from_slice(&input[..n]);
    n
}

#[cfg(test)]
mod tests {
    use super::copy_plain;
    use alloc::vec;

    #[test]
    fn copy_plain_returns_the_entire_available_prefix() {
        for len in 0..=17 {
            for first in 0..=len {
                for &delimiter in b"\r\n" {
                    let mut input = [b'a'; 17];
                    input[first..len].fill(delimiter);
                    for room in [0, 7, 8, 9, len, len + 1] {
                        let mut bytes = vec![b'x'];
                        let n = copy_plain(&mut bytes, &input[..len], 1 + room);
                        assert_eq!(n, first.min(room));
                        assert_eq!(&bytes[1..], &input[..n]);
                    }
                }
            }
        }
    }

    #[test]
    fn copy_plain_stops_at_the_first_line_break() {
        let mut bytes = b"old".to_vec();
        assert_eq!(copy_plain(&mut bytes, b"abc\r\ndef", 11), 3);
        for &delimiter in b"\r\n" {
            assert_eq!(copy_plain(&mut bytes, &[delimiter; 8], 14), 0);
        }
        assert_eq!(bytes, b"oldabc");
    }
}
