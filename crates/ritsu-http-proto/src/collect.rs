//! Commit a completed line in place, leaving a prefix open for the next one.
#[cfg(verus_only)]
use super::packed::{fields, name, stripped, token, valid, value, word};
use super::{
    field_line::{field_colon, FieldError},
    framing::is_text,
    packed::{is_token, prefix, trimmed, PREFIX},
    parse::ParseError,
};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub open spec fn text_value(s: Seq<u8>) -> bool {
    forall|i:int| 0 <= i < s.len() ==> #[trigger] s[i] == 9 || (s[i] >= 32 && s[i] != 127)
}
pub open spec fn first(s: Seq<u8>, i: int) -> bool {
    0 <= i < s.len() && s[i] == 58 && forall|j:int| 0 <= j < i ==> #[trigger] s[j] != 58
}
pub open spec fn colon(s: Seq<u8>) -> int {
    if exists|i:int| first(s,i) { choose|i:int| first(s,i) } else { s.len() as int }
}
pub proof fn unique(s: Seq<u8>, i: int)
    requires first(s,i), ensures colon(s) == i,
{
    assert(exists|j:int| first(s,j));
    assert(first(s,colon(s)));
    assert(s[i] == 58 && s[colon(s)] == 58);
}
pub open spec fn size(s: Seq<u8>) -> int {
    12 + s.len() - super::packed::discarded(s.skip(colon(s)+1))
}
#[verifier::opaque]
pub open spec fn decision(s: Seq<u8>, count: int, limit: usize) -> Result<(Seq<u8>,Seq<u8>),ParseError> {
    let i = colon(s);
    let key = s.take(i);
    let val = stripped(s.skip(i+1));
    if s.len() > 0 && (s[0] == 32 || s[0] == 9) { Err(ParseError::ObsoleteFold) }
    else if i == s.len() { Err(ParseError::InvalidHeaderName) }
    else if i > 0 && (s[i-1] == 32 || s[i-1] == 9) { Err(ParseError::WhitespaceBeforeColon) }
    else if count >= limit { Err(ParseError::TooManyHeaders) }
    else if !token(key) { Err(ParseError::InvalidHeaderName) }
    else if !text_value(val) || size(s) > u32::MAX { Err(ParseError::InvalidHeaderValue) }
    else { Ok((key,val)) }
}
pub open spec fn parsed(s: Seq<u8>, k: Seq<u8>, v: Seq<u8>) -> bool {
    &&& k.len() < s.len() && s[k.len() as int] == 58
    &&& k == s.take(k.len() as int) && token(k)
    &&& v == stripped(s.skip(k.len() as int+1)) && text_value(v)
}
}

#[cfg_attr(verus_only, verus_spec(ok => ensures ok == text_value(s@)))]
pub(super) fn valid_value(s: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= s.len(), forall|j:int| 0 <= j < i ==> #[trigger] s@[j] == 9 || (s@[j] >= 32 && s@[j] != 127),
        decreases s.len() - i,
    ))]
    while i < s.len() {
        if !is_text(s[i]) {
            return false;
        }
        i += 1;
    }
    true
}

// Keep the wire quota independent of the packed byte offsets.
#[cfg_attr(verus_only, verus_spec(requires *old(count) < usize::MAX, ensures *final(count) == *old(count) + 1))]
fn count_field(count: &mut usize) {
    *count += 1;
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(end) + 12 <= old(text).len(), valid(old(text)@.take(*old(end) as int)),
    ensures valid(final(text)@.take(*final(end) as int)),
        ({ let s = old(text)@.skip(*old(end)+12);
           let d = decision(s,*old(count) as int,limit);
           match out {
               Err(e) => d == Err(e),
               Ok(k) => d == Ok((k@,stripped(s.skip(k.len()+1)))) && *final(end) == *old(end)+size(s),
           } }),
        match out {
            Err(_) => *final(end) == *old(end) && final(text)@ == old(text)@ && *final(count) == *old(count),
            Ok(key) => {
                let s = old(text)@.skip(*old(end)+12);
                let v = stripped(s.skip(key.len()+1));
                &&& parsed(s, key@, v)
                &&& *final(count) == *old(count) + 1 && *final(count) <= limit
                &&& *old(end) + 12 <= *final(end) <= old(text).len()
                &&& final(text).len() == *final(end) + 12
                &&& final(text)@.skip(*final(end)+12) == Seq::<u8>::empty()
                &&& fields(final(text)@.take(*final(end) as int)) == fields(old(text)@.take(*old(end) as int)).push((key@, v))
            },
        },
))]
pub(super) fn commit_field<'a>(
    text: &'a mut Vec<u8>,
    end: &mut usize,
    count: &mut usize,
    limit: usize,
) -> Result<&'a [u8], ParseError> {
    let start = *end;
    let line = &text[start + PREFIX..];
    let (colon, size, p) = inspect(line, *count, limit)?;
    install(text, start, size, &p);
    *end = start + size;
    count_field(count);
    #[cfg(verus_only)]
    proof! {
        assert(text@.skip(*end+12) =~= Seq::<u8>::empty());
        let entry = text@.subrange(start as int, *end as int);
        let s = old(text)@.skip(start+12);
        let key = s.take(colon as int);
        let val = stripped(s.skip(colon+1));
        assert(name(entry) =~= key);
        assert(value(entry) =~= val);
        assert(text@.subrange(start+12, start+12+colon) =~= key);
    }
    Ok(&text[start + PREFIX..start + PREFIX + colon])
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires line.len()+12 <= usize::MAX,
    ensures match out {
        Err(e) => decision(line@,count as int,limit) == Err(e),
        Ok((c, n, p)) => {
            let v = stripped(line@.skip(c+1));
            &&& count < limit && c < line.len() && 12 + c + v.len() <= n <= line.len()+12
            &&& parsed(line@, line@.take(c as int), v)
            &&& decision(line@,count as int,limit) == Ok((line@.take(c as int),v)) && n == size(line@)
            &&& v == line@.subrange(n-12-v.len(), n-12)
            &&& word(p@,0) == n && word(p@,4) == c && word(p@,8) == v.len()
        },
    },
))]
fn inspect(
    line: &[u8],
    count: usize,
    limit: usize,
) -> Result<(usize, usize, [u8; PREFIX]), ParseError> {
    let result = field_colon(line, count, limit);
    #[cfg(verus_only)]
    proof! {
        reveal(decision);
        let s = line@;
        if result == Err(FieldError::MissingColon) {
            assert forall|j:int| !first(s,j) by { if first(s,j) { assert(s[j] == 58); } }
        } else if result != Err(FieldError::Fold) {
            let i = choose|i:int| 0 <= i < s.len() && #[trigger] s[i] == 58
                && (forall|j:int| 0 <= j < i ==> #[trigger] s[j] != 58)
                && result == (if i > 0 && (s[i-1] == 32 || s[i-1] == 9) { Err(FieldError::Space) }
                    else if count >= limit { Err(FieldError::Limit) } else { Ok(i as usize) });
            unique(s,i);
        }
    }
    let colon = match result {
        Ok(n) => n,
        Err(FieldError::Fold) => return Err(ParseError::ObsoleteFold),
        Err(FieldError::MissingColon) => return Err(ParseError::InvalidHeaderName),
        Err(FieldError::Space) => return Err(ParseError::WhitespaceBeforeColon),
        Err(FieldError::Limit) => return Err(ParseError::TooManyHeaders),
    };
    let key = &line[..colon];
    let (val, blank) = trimmed(&line[colon + 1..]);
    if !is_token(key) {
        return Err(ParseError::InvalidHeaderName);
    }
    if !valid_value(val) {
        return Err(ParseError::InvalidHeaderValue);
    }
    let size = PREFIX + line.len() - blank;
    let p = prefix(size, colon, val.len()).ok_or(ParseError::InvalidHeaderValue)?;
    #[cfg(verus_only)]
    proof! {
        assert(key@ =~= line@.take(colon as int));
        assert(line@[colon as int] == 58);
        assert(parsed(line@, key@, val@));
        assert(val@ =~= line@.subrange(size-12-val.len(), size-12));
    }
    Ok((colon, size, p))
}

#[cfg_attr(verus_only, verus_spec(
    requires 12 <= size, start + size <= old(text).len(), valid(old(text)@.take(start as int)),
        word(p@, 0) == size, word(p@, 4) + word(p@, 8) <= size - 12,
    ensures final(text).len() == start + size + 12,
        valid(final(text)@.take(start + size)),
        final(text)@.subrange(start+12, start+size) == old(text)@.subrange(start+12, start+size),
        ({ let e = final(text)@.subrange(start as int, start+size);
           &&& word(e,0) == size && word(e,4) == word(p@,4) && word(e,8) == word(p@,8)
           &&& fields(final(text)@.take(start+size)) == fields(old(text)@.take(start as int)).push((name(e), value(e))) }),
))]
fn install(text: &mut Vec<u8>, start: usize, size: usize, p: &[u8; PREFIX]) {
    text.as_mut_slice()[start..start + PREFIX].copy_from_slice(p);
    text.truncate(start + size);
    #[cfg(verus_only)]
    proof! {
        let old_fields = old(text)@.take(start as int);
        let entry = text@.skip(start as int);
        assert(entry.take(12) =~= p@);
        let pair = (name(entry), value(entry));
        assert(word(entry, 0) == size && word(entry, 4) == word(p@,4) && word(entry, 8) == word(p@,8));
        assert(entry.skip(entry.len()-pair.1.len()) =~= pair.1);
        super::record(entry, p@, pair);
        assert(text@ =~= old_fields + entry);
        super::append_fields(old_fields, entry);
        assert(fields(text@) =~= fields(old_fields).push(pair));
    }
    #[cfg(verus_only)]
    proof_decl! { let ghost complete = text@; }
    text.extend_from_slice(&[0; PREFIX]);
    #[cfg(verus_only)]
    proof! {
        assert(text@.take(start+size) =~= complete);
        assert(text@.subrange(start as int, start+size) =~= complete.skip(start as int));
        assert(text@.subrange(start+12, start+size) =~= old(text)@.subrange(start+12, start+size));
    }
}
