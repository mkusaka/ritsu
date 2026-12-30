//! The next exchange needs both the destination and its filtered fields.
use super::{location, origins, Headers, Origin, Scheme, Url};
#[cfg(verus_only)]
use crate::{packed::fields, selection::accepts};
#[cfg(verus_only)]
use vstd::{
    prelude::*,
    utf8::{encode_utf8, valid_utf8},
};

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Ready {
    url: Url,
    headers: Headers,
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Ticket(());

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Issued(());

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Sent(Ready);

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Pending {
    origin: Origin,
    headers: Headers,
    moved: bool,
    downgrade: bool,
}

#[cfg(verus_only)]
verus! {
pub(crate) open spec fn changed(a:Origin,b:Origin) -> bool {
    a.scheme != b.scheme || a.port != b.port || !origins::same(encode_utf8(a.host@),encode_utf8(b.host@))
}
impl Ready {
    pub(crate) closed spec fn key(&self) -> Origin { self.url.origin }
    pub(crate) closed spec fn target(&self) -> String { self.url.target }
    pub(crate) closed spec fn list(&self) -> Headers { self.headers }
}
impl Sent {
    pub(crate) closed spec fn request(&self) -> Ready { self.0 }
}
impl Pending {
    pub(crate) closed spec fn key(&self) -> Origin { self.origin }
    pub(crate) closed spec fn list(&self) -> Headers { self.headers }
    pub(crate) closed spec fn change(&self) -> bool { self.moved }
    pub(crate) closed spec fn down(&self) -> bool { self.downgrade }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Ready {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.key() == url.origin, r.target() == url.target, r.list() == headers))]
    pub(crate) fn start(url: Url, headers: Headers) -> Self {
        Self { url, headers }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r.0.request() == self))]
    pub(crate) fn dispatch(self) -> (Sent, Ticket) {
        (Sent(self), Ticket(()))
    }
}

impl Sent {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.0.origin == self.request().key(),
        r.0.target == self.request().target(), *r.1 == self.request().list(),
        r.2@ == self.request().key().host_value()))]
    pub(crate) fn parts(&self, _ticket: Ticket) -> (&Url, &Headers, String, Issued) {
        let url = &self.0.url;
        (url, &self.0.headers, url.origin.authority(), Issued(()))
    }

    #[cfg_attr(verus_only, verus_spec(r => requires forall|b:&[u8]| valid.requires((b,)),
        ensures r is Some ==> {
            let old_key = self.request().key();
            let next = r.unwrap().0;
            &&& r.unwrap().1 == self.request().target()
            &&& encode_utf8(r.unwrap().3@) == raw@
            &&& location::resolved(raw@,Some(&old_key),next.key(),r.unwrap().2 as int)
            &&& next.list() == self.request().list()
            &&& next.change() == changed(old_key,next.key())
            &&& next.down() == (old_key.scheme == Scheme::Https && next.key().scheme == Scheme::Http)
        }))]
    pub(crate) fn locate(
        self,
        _issued: Issued,
        raw: &[u8],
        valid: impl Fn(&[u8]) -> bool,
    ) -> Option<(Pending, String, usize, &str)> {
        let reference = std::str::from_utf8(raw).ok()?;
        let Ready { url, headers } = self.0;
        let (origin, end) = location::resolve(raw, Some(&url.origin), valid)?;
        let moved = !origin.same_as(&url.origin);
        let downgrade =
            matches!(url.origin.scheme, Scheme::Https) && matches!(origin.scheme, Scheme::Http);
        Some((
            Pending {
                origin,
                headers,
                moved,
                downgrade,
            },
            url.target,
            end,
            reference,
        ))
    }
}

impl Pending {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == (self.change(),self.down())))]
    pub(crate) fn policy(&self) -> (bool, bool) {
        (self.moved, self.downgrade)
    }

    #[cfg_attr(verus_only, verus_spec(r => requires self.list().wf(),
        ensures r.key() == self.key(), r.target() == target, r.list().wf(), r.list().marks() == self.list().marks(),
            fields(r.list().raw_bytes()) == if get || self.change() {
                fields(self.list().raw_bytes()).filter(|x:(Seq<u8>,Seq<u8>)| valid_utf8(x.0) && origins::allowed(x.0,get,self.change()))
            } else { fields(self.list().raw_bytes()) }))]
    pub(crate) fn advance(self, target: String, get: bool) -> Ready {
        let Self {
            origin,
            mut headers,
            moved,
            ..
        } = self;
        if origins::filter_needed(get, moved) {
            let keep = {
                #[cfg_attr(verus_only, verus_spec(out: bool => ensures out == origins::allowed(encode_utf8(name@),get,moved)))]
                |name: &str| origins::forward(name.as_bytes(), get, moved)
            };
            headers.retain(keep);
            #[cfg(verus_only)]
            proof! {
                let p = |n:Seq<u8>| origins::allowed(n,get,moved);
                assert(accepts(keep,p));
                let test = |x:(Seq<u8>,Seq<u8>)| valid_utf8(x.0) && p(x.0);
                assert(fields(headers.raw_bytes()) == fields(self.list().raw_bytes()).filter(test));
                assert(test =~= (|x:(Seq<u8>,Seq<u8>)| valid_utf8(x.0) && origins::allowed(x.0,get,self.change())));
            }
        }
        Ready {
            url: Url { origin, target },
            headers,
        }
    }
}
