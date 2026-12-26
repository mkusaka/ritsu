// Open-mask observations are bounded by the first seal. At most one
// further comparison may follow the last open-mask reply.
include!("inline_mask_bound.rs");
verus! {
spec fn attempts_left<T>(s:spec_fn(nat)->State<T>,a:retry::Attempt<u8>)->nat {
    if 0<a.actual<128 {(s(0).mask.last-a.op.load_timestamp) as nat} else {0nat}
}
proof fn mask_end<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,index:spec_fn(nat)->nat,
    xs:spec_fn(nat)->retry::Attempt<u8>,i:nat)->(end:nat)
    requires mask_suffix(q,s),mask_reply(s,index,xs,i),
    ensures i<=end<=i+attempts_left(s,xs(i)),mask_reply(s,index,xs,end),
        !mask_reply(s,index,xs,end+1) || !retry::refresh(xs(end),xs(end+1)),
        xs(end).end.contains(xs(i).start),
{
    let open=|k:nat|mask_reply(s,index,xs,k) && 0<xs(k).actual<128;
    if !open(i) {return i;}
    mask_limit(q,s,index,xs,i);
    let limit=(s(0).mask.last-1) as nat;
    assert forall|k:nat| #[trigger] open(k) implies retry::missed(xs(k)) && xs(k).op.load_timestamp<=limit by {
        mask_limit(q,s,index,xs,k);
    }
    let last=last_failure(xs,open,limit,i);
    if mask_reply(s,index,xs,last+1) && retry::refresh(xs(last),xs(last+1)) {
        assert(!open(last+1));
        retry::fresh(xs(last),xs(last+1));
        ThreadView::contains_trans(xs(last+1).end,xs(last).end,xs(i).start);
        last+1
    } else {last}
}
}
