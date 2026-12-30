#![feature(proc_macro_hygiene)]
#[path = "../src/origin_steps.rs"]
mod steps;
#[path = "../../ritsu-http-proto/src/packed.rs"]
mod packed;
#[path = "../../ritsu-http-proto/src/compact.rs"]
mod compact;
use steps::*;
use packed::{fields, valid};
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};
fn main() {}

verus! {
proof fn disjoint(n: Seq<u8>)
    ensures credential(n) ==> !content(n) && !preference(n),
{
    broadcast use vstd::string::is_ascii_spec_bytes;
    reveal_strlit("authorization"); reveal_strlit("cookie"); reveal_strlit("proxy-authorization");
    reveal_strlit("content-type"); reveal_strlit("content-encoding"); reveal_strlit("content-language");
    reveal_strlit("accept"); reveal_strlit("accept-encoding"); reveal_strlit("accept-language");
    reveal_strlit("cache-control"); reveal_strlit("range"); reveal_strlit("user-agent");
    assert("authorization".is_ascii() && "cookie".is_ascii() && "proxy-authorization".is_ascii());
    assert("content-type".is_ascii() && "content-encoding".is_ascii() && "content-language".is_ascii());
    assert("accept".is_ascii() && "accept-encoding".is_ascii() && "accept-language".is_ascii());
    assert("cache-control".is_ascii() && "range".is_ascii() && "user-agent".is_ascii());
    if n.len() > 0 { let first = lower(n[0]); }
}

type Field = (Seq<u8>,Seq<u8>);

fn hop(text: &mut Vec<u8>, get: bool, moved: bool)
    requires valid(old(text)@),
    ensures valid(final(text)@),
        fields(final(text)@) == fields(old(text)@).filter(|x:Field| allowed(x.0,get,moved)),
        forall|i:int| 0 <= i < fields(final(text)@).len() ==> !credential(#[trigger] fields(final(text)@)[i].0)
            || (!moved && fields(old(text)@).contains(fields(final(text)@)[i])),
{
    let keep = |_:usize, n:&[u8]| -> (out:bool)
        ensures out == allowed(n@,get,moved),
    { forward(n,get,moved) };
    let end = text.len();
    assert(text@.take(end as int) =~= text@);
    let ghost p = |n:Seq<u8>| allowed(n,get,moved);
    compact::compact(text,end,keep);
    assert(compact::agrees(keep,p));
    let ghost before = fields(old(text)@);
    let ghost test = |x:Field| p(x.0);
    assert(fields(text@) == fields(old(text)@.take(end as int)).filter(test));
    assert(test =~= (|x:Field| allowed(x.0,get,moved)));
    assert forall|i:int| 0 <= i < fields(text@).len() implies !credential(#[trigger] fields(text@)[i].0)
        || (!moved && before.contains(fields(text@)[i])) by {
        before.lemma_filter_pred(test,i);
        assert(before.filter(test).contains(fields(text@)[i]));
        before.lemma_filter_contains_rev(test,fields(text@)[i]);
        disjoint(fields(text@)[i].0);
    }
}

// Arbitrary pairs include every connected chain, including returns and loops.
type Hop = (bool, Origin, Origin);
spec fn changed(h: Hop) -> bool {
    h.1.scheme != h.2.scheme || h.1.port != h.2.port ||
        !same(vstd::utf8::encode_utf8(h.1.host@),vstd::utf8::encode_utf8(h.2.host@))
}

fn history(text: &mut Vec<u8>, hops: &[Hop])
    requires valid(old(text)@),
    ensures valid(final(text)@),
        (exists|k:int| 0 <= k < hops.len() && #[trigger] changed(hops@[k])) ==>
            forall|j:int| 0 <= j < fields(final(text)@).len() ==> !credential(#[trigger] fields(final(text)@)[j].0),
{
    let mut i = 0;
    while i < hops.len()
        invariant i <= hops.len(), valid(text@),
            (exists|k:int| 0 <= k < i && #[trigger] changed(hops@[k])) ==>
                forall|j:int| 0 <= j < fields(text@).len() ==> !credential(#[trigger] fields(text@)[j].0),
        decreases hops.len() - i,
    {
        let ghost before = fields(text@);
        let get = hops[i].0;
        let moved = !hops[i].2.same_as(&hops[i].1);
        assert(moved == changed(hops@[i as int]));
        if filter_needed(get,moved) { hop(text,get,moved); }
        assert forall|j:int| 0 <= j < fields(text@).len() && credential(#[trigger] fields(text@)[j].0) implies
            !(exists|k:int| 0 <= k <= i && #[trigger] changed(hops@[k])) by {
            let k = choose|k:int| 0 <= k < before.len() && before[k] == fields(text@)[j];
        }
        i += 1;
    }
}

// Derived pool keys compare stored host bytes exactly. A normalized host
// has no uppercase ASCII, so the redirect comparison agrees on these keys.
proof fn canonical(a: Seq<u8>, b: Seq<u8>)
    requires forall|i:int| 0 <= i < a.len() ==> lower(#[trigger] a[i]) == a[i],
        forall|i:int| 0 <= i < b.len() ==> lower(#[trigger] b[i]) == b[i],
    ensures same(a,b) == (a == b),
{
    if same(a,b) { assert(a =~= b); }
}

fn origins(a: Scheme, h: String, p: Option<u16>, b: Scheme, k: String, q: Option<u16>) -> (out: bool)
    ensures out == (a == b && same(vstd::utf8::encode_utf8(h@), vstd::utf8::encode_utf8(k@)) && effective(a,p) == effective(b,q)),
{
    let left = Origin { scheme: a, host: h, port: port(a,p) };
    let right = Origin { scheme: b, host: k, port: port(b,q) };
    left.same_as(&right)
}
}
