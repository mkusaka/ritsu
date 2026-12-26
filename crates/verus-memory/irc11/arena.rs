// Identifier allocation needs a unique Relaxed modification order.
// No payload is published by this process-local counter.
include!("retry.rs");
include!("../src/arena_id.rs");
verus! {
// Retaining the initial timestamp as an offset avoids assuming a
// specific backend timestamp for the zero-valued static.
spec fn ids(p:AtomicPointsTo<usize>,base:nat,last:nat)->bool {
    &&& base<=last
    &&& last-base<=usize::MAX
    &&& forall|t:nat| #[trigger] p.hist().contains_timestamp(t)==(base<=t<=last)
    &&& forall|t:nat|base<=t<=last ==> (#[trigger] p.hist().get(t)).is_some()
        && p.hist().get(t).unwrap().0==t-base
}

proof fn initial(p:AtomicPointsTo<usize>,base:nat,view:ThreadView)
    requires p.hist().is_singleton(base,(0usize,view)),
    ensures ids(p,base,base),
{}

proof fn issue(c:Rmw<usize>,base:nat,last:nat)
    requires valid(c),c.order==Ordering::Relaxed,ids(c.before,base,last),c.next==c.previous+1,
    ensures c.previous==last-base,c.op.load_timestamp==last,ids(c.after,base,last+1),
{
    let t=c.op.load_timestamp;
    assert(c.before.hist().contains_timestamp(t));
    assert(!c.before.hist().contains_timestamp(t+1));
    assert(t==last);
    assert forall |k:nat|base<=k<=last+1 implies (#[trigger] c.after.hist().get(k)).is_some()
        && c.after.hist().get(k).unwrap().0==k-base by {
        if k<=last { assert(c.after.hist().get(k)==c.before.hist().get(k)); }
        else {assert(c.after.hist().get(k)==Some((c.next,c.op.store_message_view)));}
    }
    assert forall|k:nat| #[trigger] c.after.hist().contains_timestamp(k)==(base<=k<=last+1) by {
        if base<=k<=last+1 {history_get_contains_timestamp(c.after.hist(),k);}
        if c.after.hist().contains_timestamp(k) {
            history_insert_contains_timestamp_cases(c.before.hist(),last+1,c.next,c.op.store_message_view,k);
        }
    }

}

// The same branch used by Arena::new can issue the old ID exactly once.
// The successful update relation is supplied for the computed CAS target.
fn success(id:usize,next:usize,Ghost(c):Ghost<Rmw<usize>>)->(out:Result<usize,usize>)
    requires id==c.previous,next==c.next,valid(c),c.order==Ordering::Relaxed,
    ensures out==Ok::<usize,usize>(id),
{Ok(id)}

fn grant(id:usize,Ghost(c):Ghost<Rmw<usize>>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>)
    ->(out:Result<Option<usize>,usize>)
    requires ids(c.before,base,last),id==c.previous,id<usize::MAX,
        valid(c),c.order==Ordering::Relaxed,c.next==id+1,
    ensures out==Ok::<Option<usize>,usize>(Some((last-base) as usize)),
        ids(c.after,base,last+1),
{
    proof {issue(c,base,last);}
    let operation=Ghost(c);
    issue_id!(id,next,success(id,next,operation))
}

proof fn refresh(a:retry::Attempt<usize>,b:retry::Attempt<usize>,base:nat,x:nat,y:nat)
    requires retry::missed(a),retry::missed(b),retry::refresh(a,b),
        ids(a.points,base,x),ids(b.points,base,y),
    ensures b.actual>a.actual,b.post==b.points,
{
    retry::fresh(a,b);
    assert(a.points.hist().contains_timestamp(a.op.load_timestamp));
    assert(b.points.hist().contains_timestamp(b.op.load_timestamp));
}

proof fn exhausted(p:AtomicPointsTo<usize>,base:nat,last:nat,ts:nat,msg:ThreadView)
    requires ids(p,base,last),p.hist().get(ts)==Some((usize::MAX,msg)),
    ensures ts==last,last-base==usize::MAX,
        forall|c:Rmw<usize>| valid(c) && c.order==Ordering::Relaxed &&
            #[trigger] c.before==p ==> c.next!=c.previous+1,
{
    assert(p.hist().contains_timestamp(ts));
    assert forall |c:Rmw<usize>| valid(c) && c.order==Ordering::Relaxed &&
        #[trigger] c.before==p implies c.next!=c.previous+1 by {
        if c.next==c.previous+1 {issue(c,base,last);}
    }
}
}

verus! {
// Arbitrary contiguous successes. The granted ID is exactly the
// zero-based index in modification order, independent of caller order.
proof fn sequence(cuts:Seq<Rmw<usize>>,base:nat,view:ThreadView,j:int)
    requires chain(cuts,0,j),cuts[0].before.hist().is_singleton(base,(0usize,view)),
        forall |k:int| 0<=k<=j ==> #[trigger] cuts[k].order==Ordering::Relaxed
            && cuts[k].next==cuts[k].previous+1,
    ensures ids(cuts[j].after,base,(base+j+1) as nat),cuts[j].previous==j,
        forall |k:int|0<=k<j ==> #[trigger] cuts[k].previous<cuts[j].previous,
    decreases j,
{
    reveal(linked);
    if j==0 {
        initial(cuts[0].before,base,view);
    } else {
        sequence(cuts,base,view,j-1);
    }
    issue(cuts[j],base,(base+j) as nat);
}

// Each failure consumes a distinct remaining counter value. A caller
// executing its own retries cannot fail indefinitely even with no
// quiescent suffix or fairness between competing callers.
proof fn retries(xs:Seq<retry::Attempt<usize>>,base:nat,high:Seq<nat>,j:int)
    requires retry::losses(xs,0,j),j<high.len(),
        forall |k:int|0<=k<=j ==> ids(#[trigger] xs[k].points,base,high[k]),
    ensures j+xs[0].actual<=xs[j].actual,j<=usize::MAX-xs[0].actual,
{
    retry::bounded(xs,0,j);
    assert(xs[0].points.hist().contains_timestamp(xs[0].op.load_timestamp));
    assert(xs[j].points.hist().contains_timestamp(xs[j].op.load_timestamp));
}
}
