// Witness an end to every chain of consecutive unsuccessful FIFO CAS
// refreshes, including when successive observations use different cuts.
include!("box_retry_bound.rs");
include!("../proofs/support/retry_suffix.rs");
verus! {
type Miss=retry::Attempt<u64>;
struct Attempts<T> {
    s:spec_fn(nat)->Machine<T>,
    actions:spec_fn(nat)->Option<u8>,
    index:spec_fn(nat)->nat,
    reply:spec_fn(nat)->Miss,
}
spec fn sealed_trace<T>(a:&Attempts<T>)->bool {
    &&& (a.s)(0).word[7]>=8
    &&& forall|j:nat| #[trigger] follows((a.s)(j),(a.s)(j+1),(a.actions)(j))
    &&& live(&(a.s)(0))
}
spec fn failed_at<T>(a:&Attempts<T>,i:nat)->bool {
    let reply=(a.reply)(i);
    retry::missed(reply) && reply.order==refresh_order()
        && reply.points==(a.s)((a.index)(i)).fifo.p
}
spec fn remaining<T>(a:&Attempts<T>,i:nat)->nat {
    let start=(a.s)(0);
    (start.fifo.last+start.word[7]-8-(a.reply)(i).op.load_timestamp) as nat
}
proof fn valid_rank<T>(a:&Attempts<T>,i:nat)
    requires sealed_trace(a),failed_at(a,i),
    ensures remaining(a,i)+(a.reply)(i).op.load_timestamp+8==(a.s)(0).fifo.last+(a.s)(0).word[7],
{
    let n=(a.index)(i);
    if n>0 {
        let j=(n-1) as nat;
        assert(follows((a.s)(j),(a.s)(j+1),(a.actions)(j)));
    }
    sealed_ceiling(a.s,a.actions,n);
    let t=(a.reply)(i).op.load_timestamp;
    assert((a.s)(n).fifo.p.hist().contains_timestamp(t));
}
proof fn end_of_losses<T>(a:&Attempts<T>,i:nat)->(last:nat)
    requires sealed_trace(a),failed_at(a,i),
    ensures i<=last<=i+remaining(a,i),failed_at(a,last),
        !failed_at(a,last+1) || !retry::refresh((a.reply)(last),(a.reply)(last+1)),
        (a.reply)(last).end.contains((a.reply)(i).start),
{
    let start=(a.s)(0);
    let limit=(start.fifo.last+start.word[7]-8) as nat;
    let eligible=|k:nat|failed_at(a,k);
    assert forall|k:nat| #[trigger] eligible(k) implies retry::missed((a.reply)(k))
        && (a.reply)(k).op.load_timestamp<=limit by {
        valid_rank(a,k);
    }
    valid_rank(a,i);
    last_failure(a.reply,eligible,limit,i)
}
}
