// Once the FIFO is sealed each further successful removal consumes a
// ticket and advances the frontier by exactly one. The mask may change
// without bound, including through repeated close calls.
include!("box_late_push.rs");
verus! {
proof fn sealed_ceiling<T>(s:spec_fn(nat)->Machine<T>,actions:spec_fn(nat)->Option<u8>,i:nat)
    requires s(0).word[7]>=8,forall|j:nat| #[trigger] follows(s(j),s(j+1),actions(j)),
    ensures s(i).word[7]>=8,
        s(i).fifo.last+s(i).word[7]==s(0).fifo.last+s(0).word[7],
    decreases i,
{
    if i>0 {
        let j=(i-1) as nat;
        sealed_ceiling(s,actions,j);
        assert(follows(s(j),s(j+1),actions(j)));
    }
}

proof fn sealed_losses<T>(s:spec_fn(nat)->Machine<T>,actions:spec_fn(nat)->Option<u8>,i:nat,
    xs:Seq<retry::Attempt<u64>>,j:int)
    requires s(0).word[7]>=8,forall|k:nat| #[trigger] follows(s(k),s(k+1),actions(k)),
        live(&s(i)),retry::losses(xs,0,j),xs[j].points==s(i).fifo.p,
    ensures xs[0].op.load_timestamp+j+8<=s(0).fifo.last+s(0).word[7],
        xs[j].post==s(i).fifo.p,xs[j].end.contains(xs[0].start),
{
    sealed_ceiling(s,actions,i);
    let m=s(i);
    assert(m.fifo.p.hist().is_max_timestamp(m.fifo.last));
    retry::bounded(xs,0,j);
    retry::finite(xs,0,j,m.fifo.last);
}
}
