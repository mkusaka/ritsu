//! Resolve the origin before doing any path or query processing.
use super::{origins, steps, Origin, Scheme};
#[cfg(verus_only)]
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns, utf8::encode_utf8};

/// An absolute http or https URL without its fragment.
///
/// Display writes the whole URL, which can be parsed again. A query can carry
/// a token, so use Debug for logs, which leaves the query out.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub struct Url {
    pub(super) origin: Origin,
    pub(super) target: String,
}

#[cfg(verus_only)]
verus! {
pub open spec fn stop(b:u8, first:bool) -> bool {
    b == 47 || b == 63 || b == 35 || (first && b == 58)
}
pub open spec fn boundary(s:Seq<u8>, start:int, end:int, first:bool) -> bool {
    start <= end <= s.len() && (end < s.len() ==> stop(s[end],first)) &&
        forall|i:int| start <= i < end ==> !stop(#[trigger] s[i],first)
}
pub(crate) open spec fn authority(s:Seq<u8>, o:Origin) -> bool {
    let h = encode_utf8(o.host@);
    let k = h.len() as int;
    &&& 0 < k <= s.len()
    &&& origins::same(h,s.take(k))
    &&& forall|i:int| 0 <= i < k ==> origins::lower(#[trigger] h[i]) == h[i]
    &&& if k == s.len() {
        (s.last() == 93 || !s.contains(58u8)) && o.port == origins::effective(o.scheme,None)
    } else {
        let d = s.skip(k+1);
        &&& s[k] == 58 && s.last() != 93
        &&& forall|i:int| 0 <= i < d.len() ==> 48 <= #[trigger] d[i] <= 57
        &&& if d.len() == 0 { o.port == origins::effective(o.scheme,None) }
            else { o.port != 0 && o.port == steps::decimal(d) }
    }
}
pub open spec fn network(s:Seq<u8>, k:int) -> bool {
    k+2 <= s.len() && s[k] == 47 && s[k+1] == 47
}
pub(crate) open spec fn resolved(s:Seq<u8>, base:Option<&Origin>, o:Origin, end:int) -> bool {
    if network(s,0) {
        base is Some && o.scheme == base.unwrap().scheme && boundary(s,2,end,false)
            && authority(s.subrange(2,end),o)
    } else if end == 0 {
        base is Some && o == *base.unwrap() && exists|i:int| #[trigger] boundary(s,0,i,true)
            && (i == s.len() || s[i] != 58)
    } else {
        exists|i:int| #[trigger] boundary(s,0,i,true) && i < s.len() && s[i] == 58 && network(s,i+1)
            && origins::same(s.take(i), if o.scheme == Scheme::Http { "http".spec_bytes() } else { "https".spec_bytes() })
            && boundary(s,i+3,end,false) && authority(s.subrange(i+3,end),o)
    }
}
}

#[cfg_attr(verus_only, verus_spec(out => requires start <= raw.len(), ensures boundary(raw@,start as int,out as int,first)))]
fn scan(raw: &[u8], start: usize, first: bool) -> usize {
    let mut i = start;
    #[cfg_attr(verus_only, verus_spec(invariant start <= i <= raw.len(),
        forall|j:int| start <= j < i ==> !stop(#[trigger] raw[j],first), decreases raw.len() - i))]
    while i < raw.len() {
        let b = raw[i];
        if b == b'/' || b == b'?' || b == b'#' || (first && b == b':') {
            return i;
        }
        i += 1;
    }
    i
}

#[cfg_attr(verus_only, verus_spec(out => ensures out is Some ==> out.unwrap().scheme == scheme && authority(raw@,out.unwrap())))]
fn parse(raw: &[u8], scheme: Scheme) -> Option<Origin> {
    let k = steps::host_end(raw);
    if k == 0 {
        return None;
    }
    let explicit = if raw.len() - k <= 1 {
        None
    } else {
        let digits = &raw[k + 1..];
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(invariant i <= digits.len(),
            forall|j:int| 0 <= j < i ==> 48 <= #[trigger] digits[j] <= 57, decreases digits.len() - i))]
        while i < digits.len() {
            if !digits[i].is_ascii_digit() {
                return None;
            }
            i += 1;
        }
        Some(steps::explicit_port(digits)?)
    };
    let host = std::str::from_utf8(&raw[..k]).ok()?.to_ascii_lowercase();
    Some(Origin {
        scheme,
        host,
        port: origins::port(scheme, explicit),
    })
}

/// Offset zero means the reference inherits the whole origin.
#[cfg_attr(verus_only, verus_spec(out => requires forall|b:&[u8]| valid.requires((b,)),
    ensures out is Some ==> resolved(raw@,base,out.unwrap().0,out.unwrap().1 as int)))]
pub(super) fn resolve(
    raw: &[u8],
    base: Option<&Origin>,
    valid: impl Fn(&[u8]) -> bool,
) -> Option<(Origin, usize)> {
    let (scheme, start) = if raw.len() >= 2 && raw[0] == b'/' && raw[1] == b'/' {
        (base?.scheme, 2)
    } else {
        let i = scan(raw, 0, true);
        if i == raw.len() || raw[i] != b':' {
            let b = base?;
            return Some((
                Origin {
                    scheme: b.scheme,
                    host: b.host.clone(),
                    port: b.port,
                },
                0,
            ));
        }
        if raw.len() - i < 3 || raw[i + 1] != b'/' || raw[i + 2] != b'/' {
            return None;
        }
        let name = &raw[..i];
        let scheme = if origins::matches(name, "http".as_bytes()) {
            Scheme::Http
        } else if origins::matches(name, "https".as_bytes()) {
            Scheme::Https
        } else {
            return None;
        };
        (scheme, i + 3)
    };
    let end = scan(raw, start, false);
    let authority = &raw[start..end];
    if !valid(authority) {
        return None;
    }
    Some((parse(authority, scheme)?, end))
}
