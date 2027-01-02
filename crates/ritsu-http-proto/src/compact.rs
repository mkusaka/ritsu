//! In-place stable selection of complete packed fields.
use super::packed::Entries;
#[cfg(verus_only)]
use super::packed::{fields, name, tail, valid, value, word};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

// Own the callback rather than capturing a mutable borrow in a second closure.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Keep<B, T> {
    Bytes(B),
    Text(T),
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == Keep::Bytes(f)))]
pub(crate) fn bytes<B>(f: B) -> Keep<B, impl FnMut(&str) -> bool> {
    typed(Keep::Bytes(f), |_: &str| false)
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == input))]
fn typed<B, T>(input: Keep<B, T>, _: T) -> Keep<B, T> {
    input
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == Keep::Text(f)))]
pub(crate) fn text<T>(f: T) -> Keep<impl FnMut(usize, &[u8]) -> bool, T> {
    typed_text(Keep::Text(f), |_: usize, _: &[u8]| false)
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == input))]
fn typed_text<B, T>(input: Keep<B, T>, _: B) -> Keep<B, T> {
    input
}

#[cfg(verus_only)]
verus! {
#[verifier::prophetic]
pub(crate) open spec fn total<B: FnMut(usize,&[u8])->bool,T: FnMut(&str)->bool>(f:Keep<B,T>) -> bool {
    match f {
        Keep::Bytes(b) => forall|i:usize,s:&[u8]| b.requires((i,s)),
        Keep::Text(t) => forall|s:&str| t.requires((s,)),
    }
}
#[verifier::prophetic]
pub(crate) open spec fn agrees<B: FnMut(usize,&[u8])->bool,T: FnMut(&str)->bool>(f:Keep<B,T>,p:spec_fn(Seq<u8>)->bool) -> bool {
    match f {
        Keep::Bytes(b) => forall|i:usize,s:&[u8],r:bool| b.ensures((i,s),r) ==> r == p(s@),
        Keep::Text(t) => (forall|s:&str,r:bool| t.ensures((s,),r) ==> r == p(vstd::utf8::encode_utf8(s@)))
            && forall|n:Seq<u8>| !vstd::utf8::valid_utf8(n) ==> !p(n),
    }
}
spec fn selected(s: Seq<u8>, p: spec_fn(Seq<u8>) -> bool) -> Seq<u8>
    decreases s.len(),
{
    if s.len() == 0 || !valid(s) { Seq::empty() } else {
        let rest = selected(tail(s), p);
        if p(name(s)) { s.take(word(s,0)) + rest } else { rest }
    }
}
proof fn prepend(s: Seq<u8>, rest: Seq<u8>)
    requires valid(s), s.len() > 0, valid(rest),
    ensures ({ let out = s.take(word(s,0)) + rest;
        valid(out) && fields(out) == seq![(name(s),value(s))] + fields(rest) }),
{
    let n = word(s,0);
    let out = s.take(n) + rest;
    assert(out.take(12) =~= s.take(12));
    assert(word(out,0) == n && word(out,4) == word(s,4) && word(out,8) == word(s,8));
    assert(tail(out) =~= rest);
    assert(name(out) =~= name(s));
    assert(value(out) =~= value(s));
}
proof fn stable(s: Seq<u8>, p: spec_fn(Seq<u8>) -> bool)
    requires valid(s),
    ensures valid(selected(s,p)), fields(selected(s,p)) == fields(s).filter(|x:(Seq<u8>,Seq<u8>)| p(x.0)),
    decreases s.len(),
{
    if s.len() > 0 {
        stable(tail(s),p);
        let test = |x:(Seq<u8>,Seq<u8>)| p(x.0);
        fields(tail(s)).lemma_filter_prepend((name(s),value(s)),test);
        if p(name(s)) { prepend(s,selected(tail(s),p)); }
    }
}
}

#[cfg_attr(verus_only, verus_spec(
    requires end <= old(text).len(), valid(old(text)@.take(end as int)),
        total(keep),
    ensures forall|p:spec_fn(Seq<u8>)->bool| #[trigger] agrees(keep,p) ==> (
        valid(final(text)@) && fields(final(text)@) == fields(old(text)@.take(end as int)).filter(|x:(Seq<u8>,Seq<u8>)| p(x.0))),
))]
pub(crate) fn compact<B: FnMut(usize, &[u8]) -> bool, T: FnMut(&str) -> bool>(
    text: &mut Vec<u8>,
    end: usize,
    mut keep: Keep<B, T>,
) {
    let (mut from, mut to) = (0, 0);
    #[cfg(verus_only)]
    proof_decl! { let ghost original = keep; }
    #[cfg_attr(verus_only, verus_spec(
        invariant to <= from <= end <= text.len(), keep == original,
            valid(text@.subrange(from as int,end as int)),
            forall|p:spec_fn(Seq<u8>)->bool| #[trigger] agrees(keep,p) ==>
                text@.take(to as int) + selected(text@.subrange(from as int,end as int),p) == selected(old(text)@.take(end as int),p),
            total(keep),
        decreases end - from,
    ))]
    while from < end {
        #[cfg(verus_only)]
        proof_decl! {
            let ghost rest = text@.subrange(from as int,end as int);
            let ghost done = text@.take(to as int);
        }
        // The complete suffix is nonempty, so it contains a full entry.
        #[expect(
            clippy::unwrap_used,
            reason = "compact's invariant makes the nonempty suffix a complete entry sequence"
        )]
        let (size, key, _) = Entries(&text[from..end]).split().unwrap();
        let retain = match &mut keep {
            Keep::Bytes(f) => f(from, key),
            Keep::Text(f) => match core::str::from_utf8(key) {
                Ok(name) => f(name),
                Err(_) => false,
            },
        };
        if retain {
            text.copy_within(from..from + size, to);
            to += size;
            #[cfg(verus_only)]
            proof! { assert(text@.take(to as int) =~= done + rest.take(size as int)); }
        }
        #[cfg(verus_only)]
        proof! {
            assert(text@.subrange(from+size,end as int) =~= tail(rest));
            assert forall|p:spec_fn(Seq<u8>)->bool| #[trigger] agrees(keep,p) implies
                text@.take(to as int) + selected(tail(rest),p) == selected(old(text)@.take(end as int),p) by {
                assert(retain == p(name(rest)));
                assert(text@.take(to as int) + selected(tail(rest),p) =~= done + selected(rest,p));
            }
        }
        from += size;
    }
    text.truncate(to);
    #[cfg(verus_only)]
    proof! {
        assert forall|p:spec_fn(Seq<u8>)->bool| #[trigger] agrees(original,p) implies
            valid(text@) && fields(text@) == fields(old(text)@.take(end as int)).filter(|x:(Seq<u8>,Seq<u8>)| p(x.0)) by {
            assert(text@ =~= selected(old(text)@.take(end as int),p));
            stable(old(text)@.take(end as int),p);
        }
    }
}
