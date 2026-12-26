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

// Keep the projection step independent of the memory model's linkage
// quantifiers. This lemma also works when several RMW types are in scope.
#[verifier::spinoff_prover]
proof fn extend_source<T>(q:Seq<Rmw<T>>,present:spec_fn(T)->bool,i:int,j:int)
    requires source(q,present,i,j-1),j<q.len(),
        present(q[j-1].previous),present(q[j-1].next),
    ensures source(q,present,i,j),
{
    assert(0<=i<j<q.len());
    assert(granted(q[i],present));
    assert forall|k:int|i<k<j implies present(#[trigger] q[k].previous) && present(q[k].next) by {
        if k<j-1 {
            assert(present(q[k].previous));
            assert(present(q[k].next));
        } else {assert(k==j-1);}
    }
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
        extend_source(q,present,i,j);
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
