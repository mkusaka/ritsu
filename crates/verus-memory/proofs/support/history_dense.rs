// A dense modification history rules out placing a successful RMW
// in a gap before the current frontier.
verus! {
spec fn frontier<T>(p:AtomicPointsTo<T>,base:nat,last:nat,value:T)->bool {
    &&& base<=last
    &&& forall|i:nat| #[trigger] p.hist().contains_timestamp(i)==(base<=i<=last)
    &&& p.hist().get(last).is_some() && p.hist().get(last).unwrap().0==value
}

proof fn extend<T>(c:Rmw<T>,base:nat,last:nat,value:T)
    requires valid(c),frontier(c.before,base,last,value),
    ensures c.op.load_timestamp==last,c.previous==value,
        frontier(c.after,base,last+1,c.next),
        c.before.hist().get(last)==Some((value,c.op.load_message_view)),
        c.after.hist().get(last+1)==Some((c.next,c.op.store_message_view)),
{
    let t=c.op.load_timestamp;
    assert(c.before.hist().contains_timestamp(t));
    assert(!c.before.hist().contains_timestamp(t+1));
    assert(t==last);
    assert forall|k:nat| #[trigger] c.after.hist().contains_timestamp(k)==(base<=k<=last+1) by {
        if base<=k<=last+1 {
            if k<=last {assert(c.before.hist().contains_timestamp(k));}
            else {history_insert_contains_inserted_timestamp(c.before.hist(),last+1,c.next,c.op.store_message_view);}
        } else if c.after.hist().contains_timestamp(k) {
            history_insert_contains_timestamp_cases(c.before.hist(),last+1,c.next,c.op.store_message_view,k);
        }
    }
}
}

verus! {
spec fn prior<V>(p:AtomicPointsTo<V>,q:AtomicPointsTo<V>,last:nat)->bool {
    forall|i:nat| i<last ==> #[trigger] q.hist().get(i)==p.hist().get(i)
}

proof fn prior_cuts<V>(c:Rmw<V>)
    requires valid(c),
    ensures prior(c.before,c.after,c.op.load_timestamp+1),
{
    assert forall|i:nat|i<c.op.load_timestamp+1 implies
        #[trigger] c.after.hist().get(i)==c.before.hist().get(i) by {}
}
}
