// Consecutive FIFO CAS losses cannot continue forever after closure.
// Their observation cuts can differ and need not be adjacent.
include!("inline_ceiling.rs");
include!("../proofs/support/retry_suffix.rs");
verus! {
spec fn at_cut<T>(s:spec_fn(nat)->State<T>,index:spec_fn(nat)->nat,
    xs:spec_fn(nat)->retry::Attempt<u64>,k:nat)->bool {
    retry::missed(xs(k)) && xs(k).order==refresh_order() && xs(k).points==s(index(k)).fifo.p
}
proof fn end_of_losses<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,index:spec_fn(nat)->nat,
    xs:spec_fn(nat)->retry::Attempt<u64>,i:nat)->(end:nat)
    requires sealed_fifo(q,s),at_cut(s,index,xs,i),
    ensures i<=end,end+xs(i).op.load_timestamp+8<=i+s(0).fifo.last+s(0).bytes[7],
        at_cut(s,index,xs,end),!at_cut(s,index,xs,end+1) || !retry::refresh(xs(end),xs(end+1)),
        xs(end).end.contains(xs(i).start),
{
    let limit=(s(0).fifo.last+s(0).bytes[7]-8) as nat;
    let eligible=|k:nat|at_cut(s,index,xs,k);
    assert forall|k:nat| #[trigger] eligible(k) implies retry::missed(xs(k)) && xs(k).op.load_timestamp<=limit by {
        let j=index(k);
        ceiling(q,s,j);
        assert(coherent(q,&s(j)));
        assert(s(j).fifo.p.hist().contains_timestamp(xs(k).op.load_timestamp));
    }
    last_failure(xs,eligible,limit,i)
}
}
