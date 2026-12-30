//! Storage shared by header and trailer fields.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Entry size, name length and value length, each a u32.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) const PREFIX: usize = 12;

#[cfg(verus_only)]
verus! {
pub open spec fn word(s: Seq<u8>, i: int) -> int {
    s[i] + 256 * s[i+1] + 65536 * s[i+2] + 16777216 * s[i+3]
}
pub open spec fn valid(s: Seq<u8>) -> bool
    decreases s.len(),
{
    let n = word(s, 0);
    s.len() == 0 || (12 <= n <= s.len() && word(s, 4) + word(s, 8) <= n - 12 && valid(s.skip(n)))
}
pub open spec fn name(s: Seq<u8>) -> Seq<u8> { s.subrange(12, 12 + word(s, 4)) }
pub open spec fn value(s: Seq<u8>) -> Seq<u8> { s.subrange(word(s, 0) - word(s, 8), word(s, 0)) }
pub open spec fn tail(s: Seq<u8>) -> Seq<u8> { s.skip(word(s, 0)) }
pub open spec fn fields(s: Seq<u8>) -> Seq<(Seq<u8>, Seq<u8>)>
    decreases s.len(),
{
    if s.len() == 0 || !valid(s) { Seq::empty() }
    else { seq![(name(s), value(s))] + fields(tail(s)) }
}
pub open spec fn tchar(b: u8) -> bool {
    48 <= b <= 57 || 65 <= b <= 90 || 97 <= b <= 122 || b == 33 || 35 <= b <= 39
    || b == 42 || b == 43 || b == 45 || b == 46 || 94 <= b <= 96 || b == 124 || b == 126
}
pub open spec fn token(s: Seq<u8>) -> bool {
    s.len() != 0 && forall|i:int| 0 <= i < s.len() ==> tchar(#[trigger] s[i])
}
pub open spec fn left(s: Seq<u8>) -> Seq<u8>
    decreases s.len(),
{
    if s.len() > 0 && (s[0] == 32 || s[0] == 9) { left(s.skip(1)) } else { s }
}
pub open spec fn right(s: Seq<u8>) -> Seq<u8>
    decreases s.len(),
{
    if s.len() > 0 && (s.last() == 32 || s.last() == 9) { right(s.drop_last()) } else { s }
}
pub open spec fn stripped(s: Seq<u8>) -> Seq<u8> { right(left(s)) }
pub open spec fn discarded(s: Seq<u8>) -> int { left(s).len() - stripped(s).len() }
pub open spec fn lower(b: u8) -> int { if 65 <= b <= 90 { b + 32 } else { b as int } }
pub open spec fn same(a: Seq<u8>, b: Seq<u8>) -> bool {
    a.len() == b.len() && forall|i:int| 0 <= i < a.len() ==> lower(#[trigger] a[i]) == lower(b[i])
}
}

/// Whether this is a token, the grammar of names of fields, methods and protocols.
#[cfg_attr(verus_only, verus_spec(ok => ensures ok == token(bytes@)))]
pub fn is_token(bytes: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(), forall|j:int| 0 <= j < i ==> tchar(#[trigger] bytes@[j]),
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() {
        if !matches!(bytes[i], b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'!' | b'#' | b'$' | b'%'
            | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
        {
            return false;
        }
        i += 1;
    }
    i != 0
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.0@ == stripped(bytes@), out.1 == discarded(bytes@), out.0.len() + out.1 <= bytes.len(),
        out.0@ == bytes@.subrange(bytes.len() - out.1 - out.0.len(), bytes.len() - out.1),
))]
pub(super) fn trimmed(bytes: &[u8]) -> (&[u8], usize) {
    let mut i = 0;
    #[cfg(verus_only)]
    proof! { assert(bytes@.skip(0) =~= bytes@); }
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(), left(bytes@) == left(bytes@.skip(i as int)),
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        #[cfg(verus_only)]
        proof! { assert(bytes@.skip(i as int).skip(1) =~= bytes@.skip(i+1)); }
        i += 1;
    }
    let mut end = bytes.len();
    #[cfg(verus_only)]
    proof! { assert(left(bytes@) =~= bytes@.subrange(i as int, end as int)); }
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= end <= bytes.len(), left(bytes@).len() == bytes.len()-i,
            stripped(bytes@) == right(bytes@.subrange(i as int, end as int)),
        decreases end - i,
    ))]
    while i < end && matches!(bytes[end - 1], b' ' | b'\t') {
        #[cfg(verus_only)]
        proof! {
            let s = bytes@.subrange(i as int, end as int);
            assert(s.last() == bytes@[end-1]);
            assert(s.drop_last() =~= bytes@.subrange(i as int, end-1));
        }
        end -= 1;
    }
    #[cfg(verus_only)]
    proof! { if i < end { assert(bytes@.subrange(i as int, end as int).last() == bytes@[end-1]); } }
    (&bytes[i..end], bytes.len() - end)
}

#[cfg_attr(verus_only, verus_spec(out => ensures out@ == stripped(bytes@), out.len() <= bytes.len()))]
pub(crate) fn trim(bytes: &[u8]) -> &[u8] {
    trimmed(bytes).0
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == lower(b)))]
fn fold(b: u8) -> u8 {
    if b.is_ascii_uppercase() {
        b + 32
    } else {
        b
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == same(a@, b@)))]
pub(super) fn matches_name(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= a.len() == b.len(), forall|j:int| 0 <= j < i ==> lower(#[trigger] a@[j]) == lower(b@[j]),
        decreases a.len() - i,
    ))]
    while i < a.len() {
        if fold(a[i]) != fold(b[i]) {
            return false;
        }
        i += 1;
    }
    true
}

// Private storage, never a wire format. Give the reader and writer the same
// byte order without relying on a native-endian conversion contract.
#[cfg_attr(verus_only, verus_spec(out => ensures out@[1] == n / 256 % 256, word(out@, 0) == n))]
fn bytes(n: u32) -> [u8; 4] {
    [
        (n % 256) as u8,
        (n / 256 % 256) as u8,
        (n / 65536 % 256) as u8,
        (n / 16777216) as u8,
    ]
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires name <= entry, value <= entry,
    ensures out.is_some() == (entry <= u32::MAX), match out {
        Some(p) => word(p@, 0) == entry && word(p@, 4) == name && word(p@, 8) == value,
        None => true,
    },
))]
pub(super) fn prefix(entry: usize, name: usize, value: usize) -> Option<[u8; PREFIX]> {
    if entry > u32::MAX as usize {
        return None;
    }
    let a = bytes(entry as u32);
    let b = bytes(name as u32);
    let c = bytes(value as u32);
    Some([
        a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], c[0], c[1], c[2], c[3],
    ])
}

#[cfg_attr(verus_only, verus_spec(n =>
    requires at + 4 <= input.len(),
    ensures n == word(input@, at as int),
))]
fn number(input: &[u8], at: usize) -> usize {
    input[at] as usize
        + 256 * input[at + 1] as usize
        + 65536 * input[at + 2] as usize
        + 16777216 * input[at + 3] as usize
}

/// Splits complete entries off the front.
#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Entries<'a>(pub(crate) &'a [u8]);
impl<'a> Entries<'a> {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires valid(old(self).0@),
        ensures valid(final(self).0@), match out {
            None => old(self).0.len() == 0 && final(self).0@ == old(self).0@,
            Some((n, k, v)) => {
                let s = old(self).0@;
                &&& 12 <= n <= s.len() && n == word(s, 0)
                &&& k@ == name(s) && v@ == value(s)
                &&& fields(s) == seq![(k@, v@)] + fields(final(self).0@)
                &&& final(self).0@ == tail(s) && final(self).0.len() + n == s.len()
            },
        },
    ))]
    pub(super) fn split(&mut self) -> Option<(usize, &'a [u8], &'a [u8])> {
        let input = self.0;
        if input.len() < PREFIX {
            return None;
        }
        let n = number(input, 0);
        let name = &input[PREFIX..PREFIX + number(input, 4)];
        let value = &input[n - number(input, 8)..n];
        self.0 = &input[n..];
        Some((n, name, value))
    }
}

/// Estimate only from bytes still available to this head. An incomplete
/// head grows later. Count one extra prefix for the open line.
#[cfg_attr(verus_only, verus_spec(size =>
    requires used <= cap,
    ensures size <= cap - used + 12 * (max_fields + 1),
        size <= input.len() + 12 * (max_fields + 1), size <= isize::MAX,
))]
pub(super) fn head_size(input: &[u8], max_fields: usize, used: usize, cap: usize) -> usize {
    let budget = cap - used;
    let end = if input.len() < budget {
        input.len()
    } else {
        budget
    };
    let mut start = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant start <= end <= input.len(),
        decreases end - start,
    ))]
    while start < end && input[start] != b'\n' {
        start += 1;
    }
    let mut at = start;
    let mut fields = 0;
    let mut size = PREFIX;
    #[cfg_attr(verus_only, verus_spec(
        invariant at <= end <= input.len(), fields <= max_fields,
            size <= at + 12 * (fields + 1),
        decreases end - at,
    ))]
    while at < end && fields < max_fields {
        at += 1;
        let first = at;
        #[cfg_attr(verus_only, verus_spec(
            invariant first <= at <= end <= input.len(),
            decreases end - at,
        ))]
        while at < end && input[at] != b'\n' {
            at += 1;
        }
        if at - first == 1 && input[first] == b'\r' {
            break;
        }
        size = size.saturating_add(PREFIX).saturating_add(at - first);
        fields += 1;
    }
    let estimate = if start > size { start } else { size };
    if estimate > isize::MAX as usize {
        isize::MAX as usize
    } else {
        estimate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_words_use_all_four_bytes() {
        let max = u32::MAX as usize;
        let p = prefix(max, 0x0102_0304, 0x0001_0000).unwrap();
        assert_eq!(number(&p, 0), max);
        assert_eq!(number(&p, 4), 0x0102_0304);
        assert_eq!(number(&p, 8), 0x0001_0000);
        if let Some(n) = max.checked_add(1) {
            assert_eq!(prefix(n, 1, 0), None);
        }
        let empty = prefix(PREFIX, 0, 0).unwrap();
        assert_eq!(Entries(&empty).split(), Some((PREFIX, &[][..], &[][..])));
    }

    #[test]
    fn head_estimate_stops_at_the_remaining_byte_or_field_budget() {
        let input = b"GET / HTTP/1.1\r\na: b\r\nc: d\r\n";
        assert_eq!(head_size(input, 2, 12, 26), 14);
        assert_eq!(head_size(input, 1, 0, input.len()), 2 * PREFIX + 5);
        assert_eq!(head_size(input, 3, 0, input.len()), 4 * PREFIX + 10);
    }
}
