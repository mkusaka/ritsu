// Shared by the whole-channel history and the FairQueue transaction.
use vstd::simple_pptr::PointsTo;

verus! {
spec fn matches_fifo<T>(q:Seq<PPtr<T>>,r:Seq<PointsTo<T>>)->bool {
    &&& q.len()==r.len()
    &&& forall|i:int| #![trigger r[i]] 0<=i<r.len() ==> r[i].pptr()==q[i] && r[i].is_init()
}
spec fn view_values<T>(r:Seq<PointsTo<T>>)->Seq<T>{
    Seq::new(r.len(),|i:int|r[i].value())
}

// Caller owns the detached batch. Reclaim every initialized witness in
// FIFO order after releasing the collection lock.
fn release_values<T>(mut detached:VecDeque<PPtr<T>>,Tracked(r):Tracked<&mut Seq<PointsTo<T>>>)
    ->(out:Vec<T>)
    requires matches_fifo(detached@,*old(r)),
    ensures final(r).len()==0,out@==view_values(*old(r)),
{
    let mut values=Vec::new();
    while detached.len()>0
        invariant matches_fifo(detached@,*r),
            values@+view_values(*r)==view_values(*old(r)),
        decreases detached.len(),
    {
        let ghost prior=*r;
        let ghost before=detached@;
        let ptr=detached.pop_front().unwrap();
        let tracked right=r.tracked_pop_front();
        values.push(ptr.into_inner(Tracked(right)));
        proof {
            assert forall|i:int| #![trigger r[i]] 0<=i<r.len() implies
                r[i].pptr()==detached@[i] && r[i].is_init() by {
                assert(prior[i+1].pptr()==before[i+1]);
            }
            assert(view_values(prior) =~= seq![right.value()]+view_values(*r));
            assert(values@+view_values(*r) =~= view_values(*old(r)));
        }
    }
    assert(values@ =~= view_values(*old(r)));
    values
}
}
