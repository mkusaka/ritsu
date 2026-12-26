// Dense histories for the shared free mask and ticket queue.
verus! {
tracked struct History<V> {
    tracked p:AtomicPointsTo<V>,
    ghost base:nat,
    ghost last:nat,
}
spec fn msg<V>(h:&History<V>)->ThreadView {h.p.hist().get(h.last).unwrap().1}
spec fn image(v:u64,sealed:bool)->bool {
    exists|b:[u8;8]| #[trigger] packed::snapshot(b) && spec_u64_from_le_bytes(b@)==v
        && (b[7]>=8 ==> sealed)
}
spec fn archive(h:&History<u64>,sealed:bool)->bool {
    forall|i:nat| h.base<=i<=h.last ==> image(#[trigger] h.p.hist().get(i).unwrap().0,sealed)
}

proof fn remember(a:&History<u64>,b:&History<u64>,before:[u8;8],after:[u8;8])
    requires archive(a,before[7]>=8),prior(a.p,b.p,b.last),b.last==a.last+1,b.base==a.base,
        before[7]>=8 ==> after[7]>=8,packed::snapshot(after),
        frontier(b.p,b.base,b.last,spec_u64_from_le_bytes(after@)),
    ensures archive(b,after[7]>=8),
{
    assert forall|i:nat| b.base<=i<=b.last implies image(#[trigger] b.p.hist().get(i).unwrap().0,after[7]>=8) by {
        if i<b.last {
            assert(b.p.hist().get(i)==a.p.hist().get(i));
            let v=a.p.hist().get(i).unwrap().0;
            assert(image(v,before[7]>=8));
            let x=choose|x:[u8;8]| #[trigger] packed::snapshot(x) && spec_u64_from_le_bytes(x@)==v
                && (x[7]>=8 ==> before[7]>=8);
            assert(packed::snapshot(x));
        } else {assert(packed::snapshot(after));}
    }
}

spec fn open_mask(h:&History<u8>)->bool {
    forall|i:nat| h.base<=i<=h.last ==> (#[trigger] h.p.hist().get(i)).unwrap().0<128
}
proof fn extend_open(a:&History<u8>,b:&History<u8>,v:u8)
    requires open_mask(a),prior(a.p,b.p,b.last),b.last==a.last+1,b.base==a.base,
        frontier(b.p,b.base,b.last,v),v<128,
    ensures open_mask(b),
{
    assert forall|i:nat| b.base<=i<=b.last implies (#[trigger] b.p.hist().get(i)).unwrap().0<128 by {
        if i<b.last {assert(b.p.hist().get(i)==a.p.hist().get(i));}
    }
}
proof fn terminal_value<V>(h:&History<V>,v:V,t:nat)
    requires frontier(h.p,h.base,h.last,v),h.p.hist().is_max_timestamp(t),
    ensures t==h.last,h.p.hist().value(t)==v,
{
    assert(h.p.hist().contains_timestamp(h.last));
    assert(h.p.hist().contains_timestamp(t));
    assert(t==h.last);
}
}
