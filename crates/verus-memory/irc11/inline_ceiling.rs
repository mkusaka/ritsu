// FIFO closure precedes mask sealing. Once the ticket word is closed,
// every further FIFO write consumes one ticket. Repeated mask writes
// cannot raise the FIFO timestamp ceiling.
include!("inline_budget.rs");
verus! {
spec fn sealed_fifo<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>)->bool {
    &&& s(0).bytes[7]>=8
    &&& forall|i:nat| #[trigger] coherent(q,&s(i))
    &&& forall|i:nat| #[trigger] progress(&s(i),&s(i+1))
}
proof fn ceiling<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,i:nat)
    requires sealed_fifo(q,s),
    ensures s(i).bytes[7]>=8,s(i).bytes[7]+s(i).fifo.last==s(0).bytes[7]+s(0).fifo.last,
    decreases i,
{
    if i>0 {
        let j=(i-1) as nat;
        ceiling(q,s,j);
        assert(progress(&s(j),&s(j+1)));
    }
}
proof fn finite_losses<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,i:nat,
    xs:Seq<retry::Attempt<u64>>,j:int)
    requires sealed_fifo(q,s),retry::losses(xs,0,j),xs[j].points==s(i).fifo.p,
    ensures xs[0].op.load_timestamp+j+8<=s(0).fifo.last+s(0).bytes[7],
        xs[j].post==s(i).fifo.p,xs[j].end.contains(xs[0].start),
{
    ceiling(q,s,i);
    assert(coherent(q,&s(i)));
    assert(s(i).fifo.p.hist().is_max_timestamp(s(i).fifo.last));
    retry::bounded(xs,0,j);
    retry::finite(xs,0,j,s(i).fifo.last);
}
}
