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

include!("../proofs/support/failed_load.rs");
verus! {
// Once the caller has seen the seal, a physical read at any later
// coherent snapshot must contradict an old open reservation candidate.
fn after_mask_seal<T>(q:&Inline<T>,expected:u8,Tracked(now):Tracked<&State<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(s):Ghost<spec_fn(nat)->State<T>>,Ghost(i):Ghost<nat>)
    ->(out:(u8,Ghost<retry::Attempt<u8>>))
    requires mask_suffix(q,s),*now==s(i),0<expected<128,
        now.mask.p.get_timestamp(old(vs)@).is_some(),
        now.mask.p.get_timestamp(old(vs)@).unwrap()>=s(0).mask.last,
    ensures out.0>=128,out.1@.actual==out.0,out.1@.expected==expected,
        out.1@.points==now.mask.p,out.1@.post==now.mask.p,out.1@.order==inspect(),
        out.1@.start==old(vs)@,out.1@.end==final(vs)@,
        s(0).mask.last<=out.1@.op.load_timestamp<=now.mask.last,
        retry::missed(out.1@),attempts_left(s,out.1@)==0,
{
    proof {
        sealed_mask(q,s,i);
        assert(coherent(q,&s(i)));
    }
    let (bits,Tracked(acq),Ghost(ld))=queue_atomic!(available q.mask,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&now.mask.p)));
    let ghost read=read_cut(now.mask.p,expected,bits,old(vs)@,vs@,acq@,ld,MASK_READ);
    proof {
        assert(now.mask.p.hist().contains_timestamp(ld.timestamp));
        assert(now.mask.p.hist().get(ld.timestamp)==Some((bits,ld.message_view)));
        assert(s(0).mask.last<=ld.timestamp<=now.mask.last);
        assert(s(i).mask.p.hist().get(ld.timestamp).unwrap().0>=128);
        assert(retry::missed(read));
        excludes_expected(read);
    }
    (bits,Ghost(read))
}
}
