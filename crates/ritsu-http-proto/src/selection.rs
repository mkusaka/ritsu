//! In-place field selection for both byte and text callbacks.
#[cfg(verus_only)]
use crate::packed::{fields, valid};
use crate::{
    compact,
    packed::{matches_name, Entries},
};
#[cfg(feature = "alloc")]
use alloc::{boxed::Box, string::String, vec::Vec};
#[cfg(verus_only)]
use vstd::{
    prelude::*,
    utf8::{encode_utf8, valid_utf8},
};

/// Header fields in wire order. Names compare without case. Every stored
/// field has been validated, so encoding one cannot inject another line.
///
/// Debug output hides the values of Authorization, Proxy-Authorization, Cookie,
/// Set-Cookie, Sec-WebSocket-Protocol and names passed to
/// [mark_sensitive](Self::mark_sensitive). It shows all others.
#[derive(Default)]
#[cfg_attr(verus_only, verus_verify)]
pub struct Headers {
    /// Entries in order, each with three lengths in front. A
    /// parser also collects the next line behind them.
    pub(super) text: Vec<u8>,
    /// Bytes of complete entries, or a fixed content type tag.
    pub(super) end: usize,
    /// Further names whose values Debug hides.
    pub(super) sensitive: Box<[String]>,
}

// A Vec cannot reach either length. Keep the layout of request and trailer fields.
#[cfg_attr(verus_only, verus_verify)]
pub(super) const TEXT: usize = usize::MAX;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const JSON: usize = usize::MAX - 1;

// The three little-endian words are entry, name and value lengths.
macro_rules! text_entry {
    () => {
        b"\x31\0\0\0\x0c\0\0\0\x19\0\0\0Content-Typetext/plain; charset=utf-8"
    };
}
macro_rules! json_entry {
    () => {
        b"\x28\0\0\0\x0c\0\0\0\x10\0\0\0Content-Typeapplication/json"
    };
}

#[cfg(verus_only)]
verus! {
pub open spec fn first(f: Seq<(Seq<u8>, Seq<u8>)>, key: Seq<u8>) -> Option<Seq<u8>>
    decreases f.len(),
{
    if f.len() == 0 { None }
    else if crate::packed::same(f[0].0, key) { Some(f[0].1) }
    else { first(f.skip(1), key) }
}
#[verifier::prophetic]
pub open spec fn accepts<F:FnMut(&str)->bool>(keep:F, p:spec_fn(Seq<u8>)->bool) -> bool {
    forall|s:&str,r:bool| keep.ensures((s,),r) ==> r == p(encode_utf8(s@))
}
pub(super) broadcast proof fn storage(h:Headers)
    ensures h.end <= h.text.len() ==> #[trigger] h.raw_bytes() == h.text@.take(h.end as int),
{}
pub(super) broadcast proof fn well_formed(h:Headers)
    ensures #[trigger] h.wf() == ((h.fixed() || h.end <= h.text.len()) && valid(h.raw_bytes())),
{}
impl Headers {
    pub closed spec fn marks(&self) -> Box<[String]> { self.sensitive }
    pub(super) open spec fn fixed(&self) -> bool {
        self.text.len() == 0 && (self.end == TEXT || self.end == JSON)
    }
    pub closed spec fn raw_bytes(&self) -> Seq<u8> {
        if self.fixed() && self.end == TEXT { text_entry!()@ }
        else if self.fixed() { json_entry!()@ }
        else { self.text@.take(self.end as int) }
    }
    pub closed spec fn wf(&self) -> bool {
        (self.fixed() || self.end <= self.text.len()) && valid(self.raw_bytes())
    }
}
}

impl Headers {
    #[cfg_attr(verus_only, verus_spec(out => requires self.wf(), ensures out@ == self.raw_bytes(), valid(out@)))]
    pub(super) fn bytes(&self) -> &[u8] {
        if self.end <= self.text.len() {
            return &self.text[..self.end];
        }
        if self.end == TEXT {
            text_entry!()
        } else {
            json_entry!()
        }
    }

    #[cfg_attr(verus_only, verus_spec(requires old(self).wf(),
        ensures final(self).wf(), final(self).raw_bytes() == old(self).raw_bytes(),
            final(self).end <= final(self).text.len(), final(self).sensitive == old(self).sensitive,
            !old(self).fixed() ==> *final(self) == *old(self),
    ))]
    pub(super) fn materialize(&mut self) {
        if self.end > self.text.len() {
            let bytes = self.bytes();
            let mut owned = Vec::with_capacity(bytes.len());
            owned.extend_from_slice(bytes);
            #[cfg(verus_only)]
            proof! {
                assert(owned@ =~= bytes@);
                assert(valid(owned@));
            }
            self.end = owned.len();
            self.text = owned;
            #[cfg(verus_only)]
            proof! {
                assert(self.text@ =~= self.raw_bytes());
                assert(valid(self.raw_bytes()));
            }
        }
    }

    /// First value of this name. Another program can use the last one, so read a
    /// field that decides about access with [get_only](Self::get_only).
    #[cfg_attr(verus_only, verus_spec(out => requires self.wf(),
        ensures (match out { Some(v) => Some(v@), None => None }) == first(fields(self.raw_bytes()), encode_utf8(name@))))]
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        let mut entries = Entries(self.bytes());
        let key = name.as_bytes();
        #[cfg_attr(verus_only, verus_spec(
            invariant valid(entries.0@),
                first(fields(entries.0@), key@) == first(fields(self.raw_bytes()), encode_utf8(name@)),
            decreases entries.0.len(),
        ))]
        loop {
            let (_, other, value) = entries.split()?;
            #[cfg(verus_only)]
            proof! {
                let f = fields(entries.0@);
                assert((seq![(other@,value@)] + f).skip(1) =~= f);
            }
            if matches_name(other, key) {
                return Some(value);
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).wf(), compact::total(keep),
        ensures final(self).end == final(self).text.len(),
            final(self).sensitive == old(self).sensitive,
            forall|p:spec_fn(Seq<u8>)->bool| #[trigger] compact::agrees(keep,p) ==>
                final(self).wf() && fields(final(self).raw_bytes()) ==
                    fields(old(self).raw_bytes()).filter(|x:(Seq<u8>,Seq<u8>)| p(x.0)),
    ))]
    pub(super) fn keep<B: FnMut(usize, &[u8]) -> bool, T: FnMut(&str) -> bool>(
        &mut self,
        keep: compact::Keep<B, T>,
    ) {
        self.materialize();
        #[cfg(verus_only)]
        proof! { assert(self.raw_bytes() =~= self.text@.take(self.end as int)); }
        compact::compact(&mut self.text, self.end, keep);
        self.end = self.text.len();
        #[cfg(verus_only)]
        proof! { assert(self.raw_bytes() =~= self.text@); }
    }

    /// Keep only fields whose name is accepted.
    #[cfg_attr(verus_only, verus_spec(
        requires old(self).wf(), forall|s:&str| keep.requires((s,)),
        ensures final(self).marks() == old(self).marks(),
            forall|p:spec_fn(Seq<u8>)->bool| #[trigger] accepts(keep,p) ==>
                final(self).wf() && fields(final(self).raw_bytes()) ==
                    fields(old(self).raw_bytes()).filter(|x:(Seq<u8>,Seq<u8>)| valid_utf8(x.0) && p(x.0)),
    ))]
    pub fn retain(&mut self, keep: impl FnMut(&str) -> bool) {
        let filter = compact::text(keep);
        self.keep(filter);
        #[cfg(verus_only)]
        proof! {
            assert forall|p:spec_fn(Seq<u8>)->bool| #[trigger] accepts(keep,p) implies
                self.wf() && fields(self.raw_bytes()) == fields(old(self).raw_bytes()).filter(|x:(Seq<u8>,Seq<u8>)| valid_utf8(x.0) && p(x.0)) by {
                let test = |n:Seq<u8>| valid_utf8(n) && p(n);
                assert forall|s:&str,r:bool| keep.ensures((s,),r) implies r == test(encode_utf8(s@)) by {
                    vstd::utf8::encode_utf8_valid_utf8(s@);
                }
                assert(compact::agrees(filter,test));
                let check = |x:(Seq<u8>,Seq<u8>)| test(x.0);
                assert(fields(self.raw_bytes()) == fields(old(self).raw_bytes()).filter(check));
                assert(check =~= (|x:(Seq<u8>,Seq<u8>)| valid_utf8(x.0) && p(x.0)));
            }
        }
    }
}
