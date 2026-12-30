#![feature(proc_macro_hygiene, allocator_ext)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../src/origin_steps.rs"]
mod origins;
#[path = "../src/url_steps.rs"]
mod steps;
#[path = "../src/location.rs"]
mod location;
#[path = "../../ritsu-http-proto/src/packed.rs"]
mod packed;
#[path = "../../ritsu-http-proto/src/compact.rs"]
mod compact;
#[path = "../../ritsu-http-proto/src/selection.rs"]
mod selection;
use origins::*;
use packed::fields;
use selection::Headers;
use location::Url;
#[path = "../src/follow.rs"]
mod follow;
use follow::{Ready, changed};
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};
fn main() {}

verus! {
pub assume_specification[String::with_capacity](capacity:usize) -> (s:String)
    ensures s@ == Seq::<char>::empty();

pub assume_specification[str::to_ascii_lowercase](s:&str) -> (r:String)
    ensures vstd::utf8::encode_utf8(r@).len() == s.spec_bytes().len(),
        forall|i:int| 0 <= i < s.spec_bytes().len() ==> #[trigger] vstd::utf8::encode_utf8(r@)[i] == lower(s.spec_bytes()[i]);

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

spec fn private_field(n:Seq<u8>) -> bool { !content(n) && !preference(n) }
spec fn clean(h:Headers) -> bool {
    let f = fields(h.raw_bytes());
    forall|j:int| 0 <= j < f.len() ==> !private_field(#[trigger] f[j].0) && !credential(f[j].0)
}

spec fn location_field(head:Headers) -> Option<Seq<u8>> {
    selection::first(fields(head.raw_bytes()), vstd::utf8::encode_utf8("location"@))
}

fn hop(r:Ready, head:&Headers, get:bool, target:String, valid:impl Fn(&[u8])->bool) -> (out:Option<Ready>)
    requires head.wf(), r.list().wf(), forall|b:&[u8]| valid.requires((b,)),
    ensures out is Some ==> {
        let next = out.unwrap();
        &&& next.list().wf()
        &&& next.target() == target
        &&& location_field(*head) is Some
        &&& exists|end:int| #[trigger] location::resolved(location_field(*head).unwrap(),Some(&r.key()),next.key(),end)
        &&& (clean(r.list()) || changed(r.key(),next.key())) ==> clean(next.list())
    },
{
    hide(selection::first);
    let (sent,ticket) = r.dispatch();
    let (url,h,host,issued) = sent.parts(ticket);
    assert(host@ == r.key().host_value());
    assert(url.origin == r.key() && url.target == r.target() && *h == r.list());
    let raw = head.get("location")?;
    let (pending,base,end,_) = sent.locate(issued,raw,valid)?;
    assert(base == r.target());
    let (moved,_) = pending.policy();
    let next = pending.advance(target,get);
    assert(location_field(*head) == Some(raw@));
    assert(location::resolved(location_field(*head).unwrap(),Some(&r.key()),next.key(),end as int));
    if get || moved {
        let ghost before = fields(r.list().raw_bytes());
        let ghost after = fields(next.list().raw_bytes());
        let ghost test = |x:Field| vstd::utf8::valid_utf8(x.0) && allowed(x.0,get,moved);
        assert(after == before.filter(test));
        assert forall|j:int| 0 <= j < after.len() && (clean(r.list()) || moved) implies
            !private_field(#[trigger] after[j].0) && !credential(after[j].0) by {
            before.lemma_filter_pred(test,j);
            assert(before.filter(test).contains(after[j]));
            before.lemma_filter_contains_rev(test,after[j]);
            let k = choose|k:int| 0 <= k < before.len() && before[k] == after[j];
            disjoint(after[j].0);
        }
    }
    Some(next)
}

type Hop = (Headers,bool,String);
spec fn link(hop:Hop, a:Origin, b:Origin) -> bool {
    &&& location_field(hop.0) is Some
    &&& exists|end:int| #[trigger] location::resolved(location_field(hop.0).unwrap(),Some(&a),b,end)
}
spec fn chain(keys:Seq<Origin>, hops:Seq<Hop>, first:Origin, out:Ready) -> bool {
    &&& keys.len() == hops.len()+1 && keys[0] == first && keys.last() == out.key()
    &&& forall|i:int| 0 <= i < hops.len() ==> #[trigger] link(hops[i],keys[i],keys[i+1])
    &&& (exists|i:int| 0 <= i < hops.len() && #[trigger] changed(keys[i],keys[i+1])) ==> clean(out.list())
}
fn history(url:Url,h:Headers,hops:&[Hop],valid:impl Fn(&[u8])->bool + Copy) -> (out:Option<(Ready,Ghost<Seq<Origin>>)>)
    requires h.wf(), forall|b:&[u8]| valid.requires((b,)),
        forall|i:int| 0 <= i < hops.len() ==> #[trigger] hops@[i].0.wf(),
    ensures out is Some ==> out.unwrap().0.list().wf(),
        out is Some ==> out.unwrap().0.target()@ == (if hops.len() == 0 { url.target@ } else { hops@.last().2@ }),
        out is Some ==> chain(out.unwrap().1@,hops@,url.origin,out.unwrap().0),
{
    let mut r = Ready::start(url,h);
    let ghost mut keys = seq![url.origin];
    let mut i = 0;
    while i < hops.len()
        invariant i <= hops.len(), r.list().wf(), forall|b:&[u8]| valid.requires((b,)),
            forall|j:int| 0 <= j < hops.len() ==> #[trigger] hops@[j].0.wf(),
            r.target()@ == (if i == 0 { url.target@ } else { hops@[i-1].2@ }),
            keys.len() == i+1, keys[0] == url.origin, keys.last() == r.key(),
            forall|k:int| 0 <= k < i ==> #[trigger] link(hops@[k],keys[k],keys[k+1]),
            (exists|k:int| 0 <= k < i && #[trigger] changed(keys[k],keys[k+1])) ==> clean(r.list()),
        decreases hops.len() - i,
    {
        let ghost previous = keys;
        r = hop(r,&hops[i].0,hops[i].1,hops[i].2.clone(),valid)?;
        proof {
            keys = keys.push(r.key());
            assert forall|k:int| 0 <= k <= i implies #[trigger] link(hops@[k],keys[k],keys[k+1]) by {
                if k < i { assert(link(hops@[k],previous[k],previous[k+1])); }
            }
            assert forall|k:int| 0 <= k <= i && #[trigger] changed(keys[k],keys[k+1]) implies clean(r.list()) by {
                if k < i { assert(changed(previous[k],previous[k+1])); }
            }
        }
        i += 1;
    }
    assert(chain(keys,hops@,url.origin,r));
    Some((r,Ghost(keys)))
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
