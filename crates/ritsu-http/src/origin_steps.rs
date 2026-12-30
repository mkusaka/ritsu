//! Origin keys and redirect field policy.
#[cfg(verus_only)]
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};

/// Transport security of an origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Scheme {
    /// Plain TCP, port 80 by default.
    Http,
    /// TLS, port 443 by default.
    Https,
}

/// Scheme, host and port. Connections and credentials are never shared
/// between different origins.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(verus_only, verus_verify)]
pub struct Origin {
    pub(super) scheme: Scheme,
    pub(super) host: String,
    pub(super) port: u16,
}

#[cfg(verus_only)]
verus! {
pub open spec fn effective(scheme: Scheme, port: Option<u16>) -> u16 {
    match port { Some(p) => p, None => if scheme == Scheme::Https { 443 } else { 80 } }
}
pub open spec fn lower(b: u8) -> int { if 65 <= b <= 90 { b + 32 } else { b as int } }
pub open spec fn same(a: Seq<u8>, b: Seq<u8>) -> bool {
    a.len() == b.len() && forall|i:int| 0 <= i < a.len() ==> lower(#[trigger] a[i]) == lower(b[i])
}
pub open spec fn content(n: Seq<u8>) -> bool {
    same(n, "content-type".spec_bytes()) || same(n, "content-encoding".spec_bytes())
    || same(n, "content-language".spec_bytes())
}
pub open spec fn preference(n: Seq<u8>) -> bool {
    same(n, "accept".spec_bytes()) || same(n, "accept-encoding".spec_bytes())
    || same(n, "accept-language".spec_bytes()) || same(n, "cache-control".spec_bytes())
    || same(n, "range".spec_bytes()) || same(n, "user-agent".spec_bytes())
}
pub open spec fn allowed(n: Seq<u8>, get: bool, moved: bool) -> bool {
    if content(n) { !get } else { !moved || preference(n) }
}
pub open spec fn credential(n: Seq<u8>) -> bool {
    same(n, "authorization".spec_bytes()) || same(n, "cookie".spec_bytes())
    || same(n, "proxy-authorization".spec_bytes())
}
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == effective(scheme, explicit)))]
pub(super) fn port(scheme: Scheme, explicit: Option<u16>) -> u16 {
    explicit.unwrap_or(match scheme {
        Scheme::Http => 80,
        Scheme::Https => 443,
    })
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (value == effective(scheme, None)),
))]
pub(super) fn omit_port(scheme: Scheme, value: u16) -> bool {
    value == port(scheme, None)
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
pub(super) fn matches(a: &[u8], b: &[u8]) -> bool {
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

impl Origin {
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.scheme == other.scheme
        && self.port == other.port && same(vstd::utf8::encode_utf8(self.host@), vstd::utf8::encode_utf8(other.host@)))))]
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        let a = self.host.as_str();
        let b = other.host.as_str();
        matches!(self.scheme, Scheme::Https) == matches!(other.scheme, Scheme::Https)
            && self.port == other.port
            && matches(a.as_bytes(), b.as_bytes())
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (get || moved)))]
pub(crate) fn filter_needed(get: bool, moved: bool) -> bool {
    moved || get
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == content(n@)))]
fn describes_content(n: &[u8]) -> bool {
    matches(n, "content-type".as_bytes())
        || matches(n, "content-encoding".as_bytes())
        || matches(n, "content-language".as_bytes())
}

/// Unknown fields might identify the caller.
#[cfg_attr(verus_only, verus_spec(out => ensures out == preference(n@)))]
fn is_preference(n: &[u8]) -> bool {
    matches(n, "accept".as_bytes())
        || matches(n, "accept-encoding".as_bytes())
        || matches(n, "accept-language".as_bytes())
        || matches(n, "cache-control".as_bytes())
        || matches(n, "range".as_bytes())
        || matches(n, "user-agent".as_bytes())
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == allowed(name@, get, moved),
    moved && credential(name@) ==> !out,
))]
pub(crate) fn forward(name: &[u8], get: bool, moved: bool) -> bool {
    #[cfg(verus_only)]
    proof! { super::disjoint(name@); }
    if describes_content(name) {
        !get
    } else {
        !moved || is_preference(name)
    }
}
