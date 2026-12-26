// Recover a unique source in any consecutive successful RMW history.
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
}
