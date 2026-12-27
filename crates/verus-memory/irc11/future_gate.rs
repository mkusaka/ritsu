// Wake and retirement set the same bit. Only a live poll can clear it.
// scripts/future-cuts.py checks all three production swap sites.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
use vstd::thread_view::{ViewSeen, ReleaseViewSeen, AcquireViewSeen};

verus! {
fn exchange(cell:&PAtomicWeakBool,publish:bool,
        Tracked(pt):Tracked<&mut AtomicPointsTo<bool>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<bool>)
    ->(out:(bool,Tracked<AcquireViewSeen>,Ghost<Rmw<bool>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,publish),
        out.0==value,
        ({
            let c=out.2@;
            &&& valid(c) && c.order==Ordering::AcqRel
            &&& c.previous==value && c.next==publish
            &&& c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@ && c.acquire==out.1@@
        }),
{
    let ghost before=*pt;
    let ghost start=vs@;
    let (old,acquire,data)=if publish {
        cell.swap(true,Ordering::AcqRel,Tracked(vs),Tracked(rel),Tracked(pt))
    } else {
        cell.swap(false,Ordering::AcqRel,Tracked(vs),Tracked(rel),Tracked(pt))
    };
    let ghost c=Rmw{before,after:*pt,previous:old,next:publish,start,end:vs@,
        release:rel@,acquire:acquire@@,op:data@,order:Ordering::AcqRel};
    proof {extend(c,base,last,value);}
    (old,acquire,Ghost(c))
}

// A burst may race the first poll, which already owns an initial entry.
// Otherwise exactly its first member owes publication, even if a later
// wake arrives after dequeue but before the flag is cleared.
proof fn burst(q:Seq<Rmw<bool>>,start:int,end:int)
    requires chain(q,start,end),start<end,
        forall|i:int| start<=i<end ==> #[trigger] q[i].next && q[i].order==Ordering::AcqRel,
        !q[end].next && q[end].order==if cfg!(weak_child_claim_control) {Ordering::Relaxed} else {Ordering::AcqRel},
    ensures q[end].previous,
        forall|i:int| start<i<=end ==> #[trigger] q[i].previous,
        forall|i:int| start<=i<end ==> #[trigger] q[end].end.contains(q[i].start),
{
    reveal(linked);
    assert forall|i:int| start<i<=end implies #[trigger] q[i].previous by {
        link(q[i-1],q[i]);
    }
    assert forall|i:int| start<=i<end implies #[trigger] q[end].end.contains(q[i].start) by {
        if receives(q[end]) {visible(q,i,end);}
    }
}

proof fn during_poll(clear:Rmw<bool>,wake:Rmw<bool>)
    requires valid(clear),valid(wake),adjacent(clear,wake),
        !clear.next,wake.next,clear.order==Ordering::AcqRel,wake.order==Ordering::AcqRel,
    ensures !wake.previous,wake.end.contains(clear.start),
{
    link(clear,wake);
    let q=seq![clear,wake];
    reveal(linked);
    assert(chain(q,0,1));
    visible(q,0,1);
}
}

verus! {
// The retiring owner first removed the child from the registry. A wake
// already beyond its exchange may still append, but a later exchange
// cannot create another publication. The map client excludes a later
// claim of this key, so all subsequent exchanges set true.
proof fn retired(q:Seq<Rmw<bool>>,cut:int,last:int)
    requires chain(q,cut,last),cut<last,
        forall|i:int| cut<=i<=last ==> #[trigger] q[i].next && q[i].order==Ordering::AcqRel,
    ensures forall|i:int| cut<i<=last ==> #[trigger] q[i].previous
            && q[i].end.contains(q[cut].start),
{
    reveal(linked);
    assert forall|i:int| cut<i<=last implies #[trigger] q[i].previous
            && q[i].end.contains(q[cut].start) by {
        link(q[i-1],q[i]);
        if receives(q[i]) {visible(q,cut,i);}
    }
}
}
