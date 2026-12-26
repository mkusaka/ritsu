// Covers arbitrary histories of priority and ordinary claims in the
// same lane. Total visits and available destination seats are separate
// service assumptions. The tracked occurrence ends at its first removal.
include!("worker_offer.rs");
verus! {
spec fn schedule(q:Seq<Rmw<u64>>,ops:Seq<Mutation>,i:int,j:int,id:u8)->bool {
    &&& chain(q,i,j) && ops.len()==q.len() && id<7 && ops[i]==Mutation::Append(id)
    &&& forall|k:int|i<=k<=j ==> #[trigger] row_step(q[k].previous,q[k].next,ops[k])
}

spec fn priority_count(ops:Seq<Mutation>,i:int,j:int)->nat
    recommends 0<=i<=j<ops.len()
    decreases j-i,
{
    if i>=j {0} else {priority_count(ops,i,j-1)+if priority(ops[j]) {1nat} else {0nat}}
}

proof fn waiting_position(q:Seq<Rmw<u64>>,ops:Seq<Mutation>,i:int,j:int,id:u8)->(n:int)
    requires schedule(q,ops,i,j,id),
        forall|k:int|i<k<=j ==> !(#[trigger] took(q[k].previous,ops[k],id)),
    ensures 0<=n<rows(q[j].next).len(),rows(q[j].next)[n]==id,
        n+priority_count(ops,i,j)<=rows(q[i].previous).len()<7,
    decreases j-i,
{
    reveal(linked);
    assert(row_step(q[j].previous,q[j].next,ops[j]));
    if i==j {
        rows(q[i].previous).len() as int
    } else {
        let prev=waiting_position(q,ops,i,j-1,id);
        link(q[j-1],q[j]);
        survivor_step(q[j].previous,q[j].next,ops[j],id,prev)
    }
}

proof fn seven_priority_claims(q:Seq<Rmw<u64>>,ops:Seq<Mutation>,i:int,j:int,id:u8)
    requires schedule(q,ops,i,j,id),priority_count(ops,i,j)>=7,
    ensures exists|k:int|i<k<=j && #[trigger] took(q[k].previous,ops[k],id),
{
    if !(exists|k:int|i<k<=j && #[trigger] took(q[k].previous,ops[k],id)) {
        waiting_position(q,ops,i,j,id);
    }
}
}
