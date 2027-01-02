//! Byte boundaries and frame rules shared with proofs/h2_frame.rs.
use super::frame::{Error, Header, ACK, END_HEADERS, PADDED, PRIORITY};
#[cfg(any(feature = "alloc", verus_only))]
use super::frame::{Input, HEADER};
use super::settings;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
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
#[cfg(any(feature = "alloc", verus_only))]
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

impl Header {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == self.padded_spec(),
    ))]
    pub(super) fn padded(self) -> bool {
        matches!(self.ty, 0 | 1 | 5) && self.flags & PADDED != 0
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == self.minimum(),
    ))]
    fn prefix(self) -> usize {
        self.padded() as usize
            + match self.ty {
                1 if self.flags & PRIORITY != 0 => 5,
                5 => 4,
                _ => 0,
            }
    }

    // Reject impossible lengths before reserving any payload space.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.decision(block)))]
    pub(super) fn check(self, block: Option<u32>) -> Result<(), Error> {
        let Self {
            len,
            ty,
            flags,
            stream,
        } = self;
        if block != (ty == 9).then_some(stream) {
            return Err(Error::Protocol);
        }
        match ty {
            // Without push, neither direction has HEADERS on an even ID.
            1 if stream % 2 == 0 => return Err(Error::Protocol),
            _ if stream == 0 && matches!(ty, 0..=3 | 5 | 9) => return Err(Error::Protocol),
            _ if stream != 0 && matches!(ty, 4 | 6 | 7 | 0x10) => return Err(Error::Protocol),
            _ => (),
        }
        match ty {
            _ if matches!(ty, 0 | 1 | 5) && len < self.prefix() => Err(Error::FrameSize),
            _ if matches!(ty, 3 | 8) && len != 4 => Err(Error::FrameSize),
            4 if len % 6 != 0 || (flags & ACK != 0 && len != 0) => Err(Error::FrameSize),
            4 if len / 6 > settings::ENTRIES => Err(Error::EnhanceYourCalm),
            5 => Err(Error::Protocol),
            6 if len != 8 => Err(Error::FrameSize),
            7 if len < 8 => Err(Error::FrameSize),
            0x10 if len < 4 => Err(Error::FrameSize),
            _ => Ok(()),
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.successor(),
    ))]
    pub(super) fn next_block(self) -> Option<u32> {
        (matches!(self.ty, 1 | 9) && self.flags & END_HEADERS == 0).then_some(self.stream)
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == self.skips(),
    ))]
    pub(super) fn discards_payload(self) -> bool {
        !matches!(self.ty, 0..=9 | 0x10) || (self.ty == 2 && self.len != 5)
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires data.len() == self.len, self.len >= self.minimum(),
        ensures ({
            let end = data.len() - (if self.padded_spec() { data@[0] as int } else { 0 });
            &&& r.is_ok() == (self.minimum() <= end)
            &&& r.is_ok() ==> r.unwrap()@ == data@.subrange(self.minimum(), end)
            &&& r.is_err() ==> r == Err(Error::Protocol)
        }),
    ))]
    pub(super) fn content(self, data: &[u8]) -> Result<&[u8], Error> {
        let pad = if self.padded() { data[0] as usize } else { 0 };
        fragment(data, self.prefix(), pad).ok_or(Error::Protocol)
    }
}

#[cfg(any(feature = "alloc", verus_only))]
impl Input {
    // Both the first and subsequent payload slices take this path.
    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).collecting(header), *old(used) + input.len() <= usize::MAX,
        ensures ({
            let left = old(self).remaining(header);
            let n = if left <= input.len() { left } else { input.len() as int };
            &&& *final(used) == *old(used) + n
            &&& final(self).scanned(Ok(r), input@.skip(n)) ==
                crate::body(header, old(self).buf@.skip(9), old(self).skipped as int, input@)
            &&& final(self).magic == old(self).magic
            &&& final(self).first == old(self).first
            &&& final(self).buf.len() <= 9 + header.len
            &&& final(self).buf@ == if header.skips() { old(self).buf@ }
                else { old(self).buf@ + input@.take(n) }
            &&& if left <= input.len() {
                &&& r == Some(header)
                &&& final(self).current.is_none()
                &&& final(self).skipped == 0
                &&& final(self).block == header.successor()
                &&& final(self).buf.len() == (if header.skips() { 9int } else { 9 + header.len })
            } else {
                &&& r.is_none()
                &&& final(self).block == old(self).block
                &&& final(self).collecting(header)
                &&& final(self).remaining(header) == left - n
            }
        }),
    ))]
    pub(super) fn payload(
        &mut self,
        header: Header,
        input: &[u8],
        used: &mut usize,
    ) -> Option<Header> {
        #[cfg(verus_only)]
        proof! { reveal(crate::body); }
        if header.discards_payload() {
            let (n, _) = take(input, header.len - self.skipped);
            self.skipped += n;
            *used += n;
            if self.skipped < header.len {
                return None;
            }
        } else {
            let end = HEADER + header.len;
            *used += gather(&mut self.buf, input, end).0;
            #[cfg(verus_only)]
            proof! {
                let n = *used - *old(used);
                assert(self.buf@.skip(9) =~= old(self).buf@.skip(9) + input@.take(n));
                if n == input.len() { assert(input@.take(n) =~= input@); }
            }
            if self.buf.len() < end {
                return None;
            }
        }
        self.current = None;
        self.skipped = 0;
        self.block = header.next_block();
        Some(header)
    }
}
