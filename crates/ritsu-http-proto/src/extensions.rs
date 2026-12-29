//! Chunk extension grammar. A quoted pair consumes its escaped byte even
//! when that byte is itself a quote or a backslash.
#[cfg(verus_only)]
use super::packed::tchar;
use super::{framing::is_text, packed::is_token};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
spec fn span(s: Seq<u8>) -> Seq<u8>
    decreases s.len(),
{
    if s.len() > 0 && tchar(s[0]) { span(s.skip(1)) } else { s }
}
spec fn quoted_end(s: Seq<u8>) -> Option<Seq<u8>>
    decreases s.len(),
{
    if s.len() == 0 { None }
    else if s[0] == 34 { Some(s.skip(1)) }
    else {
        let i = if s[0] == 92 { 1int } else { 0int };
        if i < s.len() && (s[i] == 9 || (s[i] >= 32 && s[i] != 127)) {
            quoted_end(s.skip(i+1))
        } else { None }
    }
}
spec fn atom(s: Seq<u8>) -> Option<Seq<u8>> {
    if s.len() == 0 || !tchar(s[0]) { None } else { Some(span(s)) }
}
spec fn extension(s: Seq<u8>) -> Option<Seq<u8>> {
    if s.len() == 0 || s[0] != 59 { None }
    else { match atom(s.skip(1)) {
        None => None,
        Some(t) => if t.len() == 0 || t[0] != 61 { Some(t) }
            else if t.len() > 1 && t[1] == 34 { quoted_end(t.skip(2)) }
            else { atom(t.skip(1)) },
    } }
}
pub(super) closed spec fn accepts(s: Seq<u8>) -> bool
    decreases s.len(),
{
    s.len() == 0 || match extension(s) {
        Some(t) => t.len() < s.len() && accepts(t),
        None => false,
    }
}
pub(super) proof fn empty(s: Seq<u8>)
    requires s.len() == 0,
    ensures accepts(s),
{}
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures match out { Some(t) => atom(s@) == Some(t@) && t.len() < s.len(), None => atom(s@).is_none() },
))]
fn token(s: &[u8]) -> Option<&[u8]> {
    let mut rest = s;
    #[cfg_attr(verus_only, verus_spec(
        invariant rest.len() <= s.len(), span(rest@) == span(s@),
            (rest.len() == s.len()) ==> rest@ == s@,
            rest.len() < s.len() ==> tchar(s@[0]),
        decreases rest.len(),
    ))]
    while !rest.is_empty() && is_token(&[rest[0]]) {
        rest = &rest[1..];
    }
    if rest.len() == s.len() {
        None
    } else {
        Some(rest)
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures match out { Some(t) => quoted_end(s@) == Some(t@) && t.len() < s.len(), None => quoted_end(s@).is_none() },
))]
fn quoted(s: &[u8]) -> Option<&[u8]> {
    let mut rest = s;
    #[cfg_attr(verus_only, verus_spec(
        invariant rest.len() <= s.len(), quoted_end(rest@) == quoted_end(s@),
        decreases rest.len(),
    ))]
    while !rest.is_empty() {
        if rest[0] == b'"' {
            return Some(&rest[1..]);
        }
        let i = if rest[0] == b'\\' { 1 } else { 0 };
        if i == rest.len() || !is_text(rest[i]) {
            return None;
        }
        rest = &rest[i + 1..];
    }
    None
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures match out { Some(t) => extension(s@) == Some(t@) && t.len() < s.len(), None => extension(s@).is_none() },
))]
fn one(s: &[u8]) -> Option<&[u8]> {
    if s.is_empty() || s[0] != b';' {
        return None;
    }
    let rest = token(&s[1..])?;
    if rest.is_empty() || rest[0] != b'=' {
        return Some(rest);
    }
    if rest.len() > 1 && rest[1] == b'"' {
        quoted(&rest[2..])
    } else {
        token(&rest[1..])
    }
}

#[cfg_attr(verus_only, verus_spec(ok => ensures ok == accepts(bytes@)))]
pub(super) fn valid_extensions(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    #[cfg_attr(verus_only, verus_spec(
        invariant accepts(rest@) == accepts(bytes@),
        decreases rest.len(),
    ))]
    while !rest.is_empty() {
        let Some(tail) = one(rest) else {
            return false;
        };
        rest = tail;
    }
    true
}
