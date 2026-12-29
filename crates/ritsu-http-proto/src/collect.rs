//! Commit a completed line in place, leaving a prefix open for the next one.
#[cfg(verus_only)]
use super::packed::{fields, name, stripped, token, valid, value, word};
use super::{
    field_line::{field_colon, FieldError},
    framing::is_text,
    packed::{is_token, prefix, trimmed, PREFIX},
    parse::ParseError,
};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub open spec fn text_value(s: Seq<u8>) -> bool {
    forall|i:int| 0 <= i < s.len() ==> #[trigger] s[i] == 9 || (s[i] >= 32 && s[i] != 127)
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

#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(end) + 12 <= old(text).len(), valid(old(text)@.take(*old(end) as int)),
    ensures valid(final(text)@.take(*final(end) as int)),
        match out {
            Err(_) => *final(end) == *old(end) && final(text)@ == old(text)@ && *final(count) == *old(count),
            Ok(key) => {
                let s = old(text)@.skip(*old(end)+12);
                let v = stripped(s.skip(key.len()+1));
                &&& parsed(s, key@, v)
                &&& *final(count) == *old(count) + 1 && *final(count) <= limit
                &&& *old(end) + 12 <= *final(end) <= old(text).len()
                &&& final(text).len() == *final(end) + 12
                &&& fields(final(text)@.take(*final(end) as int)) == fields(old(text)@.take(*old(end) as int)).push((key@, v))
            },
        },
))]
pub(super) fn push<'a>(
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
    *count += 1;
    #[cfg(verus_only)]
    proof! {
        assert(*count == *old(count) + 1);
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
        Err(_) => true,
        Ok((c, n, p)) => {
            let v = stripped(line@.skip(c+1));
            &&& count < limit && c < line.len() && 12 + c + v.len() <= n <= line.len()+12
            &&& parsed(line@, line@.take(c as int), v)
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
    let colon = match field_colon(line, count, limit) {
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
