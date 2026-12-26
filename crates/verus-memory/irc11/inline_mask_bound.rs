// The seal timestamp bounds only open replies. Repeated mask releases
// after closure can extend the history indefinitely.
include!("inline_retry_end.rs");
verus! {
spec fn mask_suffix<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>)->bool {
    &&& s(0).bits>=128
    &&& forall|i:nat| #[trigger] coherent(q,&s(i))
    &&& forall|i:nat| #[trigger] progress(&s(i),&s(i+1))
}
proof fn sealed_mask<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,i:nat)
    requires mask_suffix(q,s),
    ensures s(i).bits>=128,s(i).mask.last>=s(0).mask.last,
        forall|k:nat| s(0).mask.last<=k<=s(i).mask.last ==> (#[trigger] s(i).mask.p.hist().get(k)).unwrap().0>=128,
    decreases i,
{
    assert(coherent(q,&s(i)));
    if i>0 {
        let j=(i-1) as nat;
        sealed_mask(q,s,j);
        assert(progress(&s(j),&s(j+1)));
        assert forall|k:nat| s(0).mask.last<=k<=s(i).mask.last implies
            (#[trigger] s(i).mask.p.hist().get(k)).unwrap().0>=128 by {
            if k<s(i).mask.last {assert(s(i).mask.p.hist().get(k)==s(j).mask.p.hist().get(k));}
        }
    }
}
spec fn mask_reply<T>(s:spec_fn(nat)->State<T>,index:spec_fn(nat)->nat,
    xs:spec_fn(nat)->retry::Attempt<u8>,k:nat)->bool {
    retry::missed(xs(k)) && xs(k).order==inspect() && xs(k).points==s(index(k)).mask.p
        && 0<xs(k).expected<128
}
proof fn mask_limit<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,index:spec_fn(nat)->nat,
    xs:spec_fn(nat)->retry::Attempt<u8>,k:nat)
    requires mask_suffix(q,s),mask_reply(s,index,xs,k),xs(k).actual<128,
    ensures xs(k).op.load_timestamp<s(0).mask.last,
{
    let i=index(k);
    sealed_mask(q,s,i);
    assert(coherent(q,&s(i)));
    let t=xs(k).op.load_timestamp;
    assert(s(i).mask.p.hist().contains_timestamp(t));
    assert(s(i).mask.p.hist().get(t)==Some((xs(k).actual,xs(k).op.load_message_view)));
}
}
