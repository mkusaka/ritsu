#[cfg(verus_only)]
use super::policy::*;
use super::{length::length, Field};
use crate::framing;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

// Borrow the pseudo-fields until the entire section has passed validation.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub(crate) struct Slots<'a> {
    pub method: Option<&'a Vec<u8>>,
    pub scheme: Option<&'a Vec<u8>>,
    pub path: Option<&'a Vec<u8>>,
    pub authority: Option<&'a Vec<u8>>,
    pub host: Option<&'a Vec<u8>>,
    pub regular: bool,
    pub length: Option<u64>,
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == clean(s@,name), no_unwind))]
pub(crate) fn clean_bytes(s: &[u8], name: bool) -> bool {
    if s.is_empty() {
        return !name;
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant 0 < s.len(), i <= s.len(),
            forall|j:int| 0 <= j < i ==> allowed(#[trigger] s@[j],name,j == 0 || j+1 == s.len()),
        decreases s.len() - i,
    ))]
    while i < s.len() {
        let b = s[i];
        if name {
            if fold(b) != b {
                return false;
            }
        } else if !framing::is_text(b)
            || ((i == 0 || i + 1 == s.len()) && (b == b' ' || b == b'\t'))
        {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == lower(b), no_unwind))]
fn fold(b: u8) -> u8 {
    match b {
        b'A'..=b'Z' => b + 32,
        _ => b,
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == same_bytes(a@,b@,case_insensitive), no_unwind))]
fn same<const N: usize>(a: &[u8], b: &[u8; N], case_insensitive: bool) -> bool {
    if a.len() != N {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= a.len() == N,
            forall|j:int| 0 <= j < i ==> matches_byte(#[trigger] a@[j],b@[j],case_insensitive),
        decreases a.len() - i,
    ))]
    while i < a.len() {
        if a[i] != b[i] && (!case_insensitive || fold(a[i]) != fold(b[i])) {
            return false;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! { if !case_insensitive { assert(a@ =~= b@); } }
    true
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == same_bytes(a@,b@,true), no_unwind))]
fn authority_matches(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= a.len() == b.len(), forall|j:int| 0 <= j < i ==> matches_byte(#[trigger] a@[j],b@[j],true),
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

#[cfg_attr(verus_only, verus_spec(r => ensures r == scheme_bytes(v@), no_unwind))]
fn scheme(v: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= v.len(), forall|j:int| 0 <= j < i ==> scheme_char(#[trigger] v@[j], j == 0),
        decreases v.len() - i,
    ))]
    while i < v.len() {
        match v[i] {
            b'a'..=b'z' | b'A'..=b'Z' => (),
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                if i == 0 {
                    return false;
                }
            }
            _ => return false,
        }
        i += 1;
    }
    i != 0
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == hop(n@), no_unwind))]
pub(crate) fn connection(n: &[u8]) -> bool {
    same(n, b"connection", false)
        || same(n, b"proxy-connection", false)
        || same(n, b"keep-alive", false)
        || same(n, b"transfer-encoding", false)
        || same(n, b"upgrade", false)
}

#[allow(
    clippy::question_mark,
    reason = "Verus needs explicit returns for no_unwind"
)]
#[cfg_attr(verus_only, verus_spec(r => ensures r == transition(q,*f), no_unwind))]
fn accept<'a>(q: Slots<'a>, f: &'a Field) -> Option<Slots<'a>> {
    let n = f.name.as_slice();
    let v = f.value.as_slice();
    if !clean_bytes(n, true) || !clean_bytes(v, false) {
        return None;
    }
    let mut next = q;
    if n[0] == b':' {
        if q.regular || v.is_empty() {
            return None;
        }
        if same(n, b":method", false) && q.method.is_none() && !same(v, b"CONNECT", false) {
            next.method = Some(&f.value);
        } else if same(n, b":scheme", false) && q.scheme.is_none() && scheme(v) {
            next.scheme = Some(&f.value);
        } else if same(n, b":path", false)
            && q.path.is_none()
            && (v[0] == b'/' || same(v, b"*", false))
        {
            next.path = Some(&f.value);
        } else if same(n, b":authority", false) && q.authority.is_none() && v[0] != b':' {
            next.authority = Some(&f.value);
        } else {
            return None;
        }
    } else {
        next.regular = true;
        if connection(n) || (same(n, b"te", false) && !same(v, b"trailers", true)) {
            return None;
        }
        if same(n, b"host", false) {
            if q.host.is_some() || v.is_empty() || v[0] == b':' {
                return None;
            }
            if let Some(a) = q.authority {
                if !authority_matches(a.as_slice(), v) {
                    return None;
                }
            }
            next.host = Some(&f.value);
        }
        if same(n, b"content-length", false) {
            next.length = length(v, q.length);
            if next.length.is_none() {
                return None;
            }
        }
    }
    Some(next)
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == valid(list@,trailers), no_unwind))]
pub(crate) fn validate(list: &[Field], trailers: bool) -> Option<Slots<'_>> {
    let mut slots = Slots {
        method: None,
        scheme: None,
        path: None,
        authority: None,
        host: None,
        regular: trailers,
        length: None,
    };
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= list.len(), scan(list@.take(i as int),trailers) == Some(slots),
        decreases list.len() - i,
    ))]
    while i < list.len() {
        #[cfg(verus_only)]
        proof! {
            assert(list@.take(i+1).drop_last() =~= list@.take(i as int));
            assert(list@.take(i+1).last() == list@[i as int]);
        }
        let Some(next) = accept(slots, &list[i]) else {
            #[cfg(verus_only)]
            proof! { failed(list@,i+1,trailers); }
            return None;
        };
        slots = next;
        i += 1;
    }
    #[cfg(verus_only)]
    proof! { assert(list@.take(i as int) =~= list@); }
    if trailers {
        if slots.length.is_some() || slots.host.is_some() {
            return None;
        }
    } else if slots.method.is_none()
        || slots.scheme.is_none()
        || slots.path.is_none()
        || (slots.authority.is_none() && slots.host.is_none())
    {
        return None;
    }
    Some(slots)
}
