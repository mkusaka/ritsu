use super::{check::Slots, length::lengths, Field};
use vstd::prelude::*;

verus! {
pub(crate) open spec fn allowed(b:u8, name:bool, edge:bool) -> bool {
    if name { !(65 <= b <= 90) }
    else { (b == 9 || (32 <= b && b != 127)) && !(edge && (b == 9 || b == 32)) }
}
pub(crate) open spec fn clean(s:Seq<u8>, name:bool) -> bool {
    (!name || s.len() > 0) && forall|j:int| 0 <= j < s.len() ==>
        allowed(#[trigger] s[j],name,j == 0 || j+1 == s.len())
}
pub(crate) open spec fn lower(b:u8) -> u8 { if 65 <= b <= 90 { (b+32) as u8 } else { b } }
pub(crate) open spec fn matches_byte(a:u8, b:u8, fold:bool) -> bool {
    a == b || (fold && lower(a) == lower(b))
}
pub(crate) open spec fn same_bytes(a:Seq<u8>, b:Seq<u8>, fold:bool) -> bool {
    if fold { a.len() == b.len() && forall|j:int| 0 <= j < a.len() ==>
        matches_byte(#[trigger] a[j],b[j],true) }
    else { a == b }
}
pub(crate) open spec fn scheme_char(b:u8, first:bool) -> bool {
    65 <= b <= 90 || 97 <= b <= 122 || (!first && (48 <= b <= 57 || b == 43 || b == 45 || b == 46))
}
pub(crate) open spec fn scheme_bytes(v:Seq<u8>) -> bool {
    v.len() > 0 && forall|j:int| 0 <= j < v.len() ==> scheme_char(#[trigger] v[j], j == 0)
}
pub(crate) open spec fn hop(n:Seq<u8>) -> bool {
    n == b"connection"@ || n == b"proxy-connection"@ || n == b"keep-alive"@
    || n == b"upgrade"@ || n == b"transfer-encoding"@
}

pub(crate) open spec fn transition(q: Slots, f: Field) -> Option<Slots> {
    let n = f.name@;
    let v = f.value@;
    let x = Some(&f.value);
    if !clean(n,true) || !clean(v,false) { None }
    else if n[0] == 58 {
        if q.regular || v.len() == 0 { None }
        else if n == b":method"@ && q.method.is_none() && v != b"CONNECT"@ { Some(Slots { method:x, ..q }) }
        else if n == b":path"@ && q.path.is_none() && (v[0] == 47 || v == b"*"@) { Some(Slots { path:x, ..q }) }
        else if n == b":scheme"@ && q.scheme.is_none() && scheme_bytes(v) { Some(Slots { scheme:x, ..q }) }
        else if n == b":authority"@ && q.authority.is_none() && v[0] != 58 { Some(Slots { authority:x, ..q }) }
        else { None }
    } else if hop(n) || (n == b"te"@ && !same_bytes(v,b"trailers"@,true)) { None }
    else if n == b"host"@ {
        if q.host.is_some() || v.len() == 0 || v[0] == 58 || (q.authority.is_some() && !same_bytes(q.authority.unwrap()@,v,true)) { None }
        else { Some(Slots { regular:true, host:x, ..q }) }
    } else if n == b"content-length"@ {
        let agreed = lengths(v,0,0,0,q.length);
        if agreed.is_none() { None } else { Some(Slots { regular:true, length:agreed, ..q }) }
    } else { Some(Slots { regular:true, ..q }) }
}

pub(crate) open spec fn scan<'a>(fs: Seq<Field>, trailers:bool) -> Option<Slots<'a>>
    decreases fs.len(),
{
    if fs.len() == 0 {
        Some(Slots { method:None, scheme:None, path:None, authority:None, host:None, regular:trailers, length:None })
    } else {
        match scan(fs.drop_last(),trailers) {
            None => None, Some(q) => transition(q,fs.last()),
        }
    }
}

pub(crate) proof fn failed(fs: Seq<Field>, k:int, trailers:bool)
    requires 0 <= k <= fs.len(), scan(fs.take(k),trailers).is_none(),
    ensures scan(fs,trailers).is_none(),
    decreases fs.len(),
{
    if k < fs.len() {
        assert(fs.drop_last().take(k) =~= fs.take(k));
        failed(fs.drop_last(),k,trailers);
    } else { assert(fs.take(k) =~= fs); }
}

pub(crate) open spec fn valid<'a>(fs:Seq<Field>, trailers:bool) -> Option<Slots<'a>> {
    match scan(fs,trailers) {
        Some(q) => if (if trailers { q.length.is_none() && q.host.is_none() }
            else { q.method.is_some() && q.scheme.is_some() && q.path.is_some()
                && (q.authority.is_some() || q.host.is_some()) }) { Some(q) } else { None },
        None => None,
    }
}
}
