//! Byte boundaries shared with proofs/h2_frame.rs.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(r =>
    requires header.len() >= 3,
    ensures ({
        let n = header@[0] * 65536 + header@[1] * 256 + header@[2];
        &&& r.is_some() == (n <= limit)
        &&& r.is_some() ==> r.unwrap() == n && n <= 16777215
    }),
))]
pub(super) fn size(header: &[u8], limit: usize) -> Option<usize> {
    let n = header[0] as usize * 65536 + header[1] as usize * 256 + header[2] as usize;
    if n > limit {
        None
    } else {
        Some(n)
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.is_some() == (prefix + padding <= data.len()),
        r.is_some() ==> r.unwrap()@ == data@.subrange(prefix as int, data.len() - padding),
))]
pub(super) fn fragment(data: &[u8], prefix: usize, padding: usize) -> Option<&[u8]> {
    if prefix > data.len() || padding > data.len() - prefix {
        None
    } else {
        Some(&data[prefix..data.len() - padding])
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.0 <= input.len(), r.0 <= room,
        r.0 == room || r.0 == input.len(),
        r.1@ == input@.skip(r.0 as int),
))]
pub(super) fn take(input: &[u8], room: usize) -> (usize, &[u8]) {
    let n = if input.len() < room {
        input.len()
    } else {
        room
    };
    (n, &input[n..])
}

// Stop exactly at the first mismatch, including that byte in the count.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.0 <= input.len(), r.0 <= expected.len(),
        r.2@ == input@.skip(r.0 as int),
        r.1 ==> r.0 == input.len() || r.0 == expected.len(),
        !r.1 ==> r.0 > 0 && input@[r.0 - 1] != expected@[r.0 - 1],
        forall|i: int| 0 <= i < r.0 && (r.1 || i + 1 < r.0) ==>
            #[trigger] input@[i] == expected@[i],
))]
pub(super) fn magic<'a>(input: &'a [u8], expected: &[u8]) -> (usize, bool, &'a [u8]) {
    let mut n = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant n <= input.len(), n <= expected.len(),
            forall|i: int| 0 <= i < n ==> #[trigger] input@[i] == expected@[i],
        decreases input.len() - n,
    ))]
    while n < input.len() && n < expected.len() {
        if input[n] != expected[n] {
            return (n + 1, false, &input[n + 1..]);
        }
        n += 1;
    }
    (n, true, &input[n..])
}

// First up to nine bytes, then up to the validated frame boundary.
#[cfg_attr(verus_only, verus_spec(r =>
    requires old(buf).len() <= end,
    ensures r.0 <= input.len(), final(buf).len() <= end,
        final(buf).len() == end || r.0 == input.len(),
        final(buf)@ == old(buf)@ + input@.take(r.0 as int),
        r.1@ == input@.skip(r.0 as int),
))]
pub(super) fn gather<'a>(buf: &mut Vec<u8>, input: &'a [u8], end: usize) -> (usize, &'a [u8]) {
    let (n, rest) = take(input, end - buf.len());
    buf.extend_from_slice(&input[..n]);
    (n, rest)
}

#[cfg_attr(verus_only, verus_spec(ok =>
    requires *old(pos) <= len,
    ensures ok == (*old(pos) + n <= len),
        *final(pos) == if ok { *old(pos) + n } else { *old(pos) as int },
        *final(pos) <= len,
))]
pub(super) fn advance(pos: &mut usize, n: usize, len: usize) -> bool {
    if n > len - *pos {
        return false;
    }
    *pos += n;
    true
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires pos <= data.len(),
    ensures r@ == data@.skip(pos as int),
))]
pub(super) fn pending(data: &[u8], pos: usize) -> &[u8] {
    &data[pos..]
}
