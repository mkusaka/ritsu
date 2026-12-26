// Find the source of a successful claim in a modification history,
// even if a slot, an address or the entire packed word was reused.
include!("inline_phase.rs");
include!("../proofs/support/slot_route.rs");
verus! {
spec fn granted<T>(r:Rmw<T>,present:spec_fn(T)->bool)->bool {
    !present(r.previous) && present(r.next)
}
spec fn removed<T>(r:Rmw<T>,present:spec_fn(T)->bool)->bool {
    present(r.previous) && !present(r.next)
}
spec fn source<T>(q:Seq<Rmw<T>>,present:spec_fn(T)->bool,i:int,j:int)->bool {
    &&& 0<=i<j<q.len()
    &&& granted(q[i],present)
    &&& forall|k:int|i<k<j ==> present(#[trigger] q[k].previous) && present(q[k].next)
}

// Start where the slot was absent. Any subsequent destructive claim
// must have a unique matching grant, regardless of intervening churn.
proof fn origin<T>(q:Seq<Rmw<T>>,present:spec_fn(T)->bool,start:int,j:int)->(i:int)
    requires chain(q,start,j),!present(q[start].previous),present(q[j].previous),
    ensures source(q,present,i,j),start<=i,chain(q,i,j),
    decreases j-start,
{
    reveal(linked);
    assert(start<j);
    link(q[j-1],q[j]);
    if present(q[j-1].previous) {
        let i=origin(q,present,start,j-1);
        assert forall|k:int|i<k<j implies present(#[trigger] q[k].previous) && present(q[k].next) by {
            if k<j-1 { assert(present(q[k].previous)); }
        }
        i
    } else {
        j-1
    }
}

proof fn unique<T>(q:Seq<Rmw<T>>,present:spec_fn(T)->bool,i:int,h:int,j:int)
    requires source(q,present,i,j),source(q,present,h,j),
    ensures i==h,
{
    if i<h {assert(present(q[h].previous));}
    if h<i {assert(present(q[i].previous));}
}

// Each rising edge is annotated with the publication it followed.
// The caller supplies the claim, without identifying the producer.
proof fn ticket_origin(q:Seq<Rmw<u64>>,tags:Seq<Publish>,id:u8,j:int)->(i:int)
    requires id<7,chain(q,0,j),!ticket(id)(q[0].previous),removed(q[j],ticket(id)),
        q[j].order==commit(),tags.len()==q.len(),
        forall|k:int|0<=k<j && granted(#[trigger] q[k],ticket(id)) ==>
            q[k].order==commit() && q[k].start.contains(tags[k].end),
    ensures source(q,ticket(id),i,j),q[j].end.contains(tags[i].end),
        forall|h:int| #[trigger] source(q,ticket(id),h,j) ==> h==i,
{
    let i=origin(q,ticket(id),0,j);
    published(q,i,j,tags[i].end);
    assert forall|h:int| #[trigger] source(q,ticket(id),h,j) implies h==i by {
        unique(q,ticket(id),h,i,j);
    }
    i
}

// The free mask starts full. Reuse starts just after a successful
// reservation consumed the initial free bit.
proof fn mask_origin(m:Seq<Rmw<u8>>,tags:Seq<Publish>,id:u8,start:int,j:int)->(i:int)
    requires id<7,chain(m,start,j),!bit(id)(m[start].previous),removed(m[j],bit(id)),
        m[j].order==reserve_order(),tags.len()==m.len(),
        forall|k:int|start<=k<j && granted(#[trigger] m[k],bit(id)) ==>
            m[k].order==recycle_order() && m[k].start.contains(tags[k].end),
    ensures source(m,bit(id),i,j),m[j].end.contains(tags[i].end),
        forall|h:int| #[trigger] source(m,bit(id),h,j) ==> h==i,
{
    let i=origin(m,bit(id),start,j);
    recycle(m,i,j,tags[i].end);
    assert forall|h:int| #[trigger] source(m,bit(id),h,j) implies h==i by {
        unique(m,bit(id),h,i,j);
    }
    i
}
}
