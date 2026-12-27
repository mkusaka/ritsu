// One private driver token. Interrupt delivery remains an OS assumption.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/io/token_access.rs");
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};

verus! {
const EMPTY:u8=0;
const PARKED:u8=1;
const NOTIFIED:u8=2;

fn exchange(cell:&PAtomicWeakU8,publish:bool,
    Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<u8>)
    ->(out:(bool,Ghost<Rmw<u8>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,if publish {NOTIFIED} else {EMPTY}),
        out.0==(publish && value==PARKED),
        ({
            let c=out.1@;
            &&& valid(c) && c.order==Ordering::AcqRel
            &&& c.previous==value && c.next==(if publish {NOTIFIED} else {EMPTY}) && c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@
        }),
{
    let tracked rel=ReleaseViewSeen::new();
    let next=if publish {NOTIFIED} else {EMPTY};
    let (previous,acquire,data)=token_swap!(cell,next,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *pt)));
    let ghost c=Rmw{before:*old(pt),after:*pt,previous,next,start:old(vs)@,end:vs@,
        release:rel@,acquire:acquire@@,op:data@,order:Ordering::AcqRel};
    proof {extend(c,base,last,value);}
    let wake=publish && interrupt_due!(previous);
    let requested=if cfg!(drop_interrupt_control) {false} else {wake};
    assert(requested==(publish && value==PARKED));
    (requested,Ghost(c))
}

// A failed park does not publish a new state. Its cleanup uses exchange.
// The error byte is not treated as a receipt for another thread's view.
fn prepare(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,
    Ghost(last):Ghost<nat>,Ghost(value):Ghost<u8>)->(out:(bool,Ghost<Option<Rmw<u8>>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
    ensures cell.loc()==final(pt).loc(),
        out.0==out.1@.is_some(),
        if out.0 {
            let c=out.1@.unwrap();
            &&& value==EMPTY && frontier(*final(pt),base,last+1,PARKED)
            &&& valid(c) && c.order==Ordering::AcqRel
            &&& c.previous==EMPTY && c.next==PARKED && c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@
        } else {*final(pt)==*old(pt) && out.1@.is_none()},
{
    let tracked rel=ReleaseViewSeen::new();
    let (result,acquire,data)=token_park!(cell,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *pt)));
    if result.is_err() {return (false,Ghost(None));}
    let ghost c=Rmw{before:*old(pt),after:*pt,previous:EMPTY,next:PARKED,
        start:old(vs)@,end:vs@,release:rel@,acquire:acquire@@,op:data@,order:Ordering::AcqRel};
    proof {extend(c,base,last,value);}
    (true,Ghost(Some(c)))
}

// Publications can win before the park CAS or race its failure cleanup.
// Failed CAS observations do not insert a modification. The first cut
// is the preceding owner reset and the last cut clears the notifications.
proof fn early(q:Seq<Rmw<u8>>,a:int,b:int)
    requires chain(q,a,b),a+1<b,q[a].next==EMPTY,q[b].next==EMPTY,
        forall|i:int| a<i<b ==> #[trigger] q[i].next==NOTIFIED,
        forall|i:int| a<=i<=b ==> #[trigger] q[i].order==Ordering::AcqRel,
    ensures q[b].previous==NOTIFIED,
        forall|i:int| a<i<b ==> #[trigger] q[i].previous!=PARKED
            && q[b].end.contains(q[i].start),
{
    reveal(linked);
    link(q[b-1],q[b]);
    assert forall|i:int| a<i<b implies #[trigger] q[i].previous!=PARKED
        && q[b].end.contains(q[i].start) by {
        link(q[i-1],q[i]);
        visible(q,i,b);
    }
}

// Between two owner claims, every wake while the owner is asleep is
// remote. Exactly the first one owes a write, even if writes are delayed.
proof fn sleeping(q:Seq<Rmw<u8>>,a:int,b:int)
    requires chain(q,a,b),a+1<b,q[a].next==PARKED,q[b].next==EMPTY,
        forall|i:int| a<i<b ==> #[trigger] q[i].next==NOTIFIED,
        forall|i:int| a<=i<=b ==> #[trigger] q[i].order==Ordering::AcqRel,
    ensures q[b].previous==NOTIFIED,
        forall|i:int| a<i<b ==> (#[trigger] q[i].previous==PARKED <==> i==a+1)
            && q[b].end.contains(q[i].start),
{
    reveal(linked);
    link(q[b-1],q[b]);
    assert forall|i:int| a<i<b implies (#[trigger] q[i].previous==PARKED <==> i==a+1)
        && q[b].end.contains(q[i].start) by {
        link(q[i-1],q[i]);
        visible(q,i,b);
    }
}
}

// A watchdog publishes true before starting a quiet interval.
// Only callers which reached a swap participate. A failed fast-path
// load, abandonment or another announcement ends the modeled interval.
verus! {
fn clear_rest(cell:&PAtomicWeakBool,owner:bool,
    Tracked(pt):Tracked<&mut AtomicPointsTo<bool>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<bool>)
    ->(out:(bool,Ghost<Rmw<bool>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,false),
        out.0==if owner {value} else {!value},
        ({
            let c=out.1@;
            &&& valid(c) && c.order==Ordering::AcqRel
            &&& c.previous==value && !c.next && c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@
        }),
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,acquire,data)=token_swap!(cell,false,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *pt)));
    let ghost c=Rmw{before:*old(pt),after:*pt,previous,next:false,start:old(vs)@,end:vs@,
        release:rel@,acquire:acquire@@,op:data@,order:Ordering::AcqRel};
    proof {extend(c,base,last,value);}
    let was=if cfg!(ignore_rest_claim_control) {true} else {previous};
    let report=if owner {was} else {!was};
    assert(report==(owner==value));
    (report,Ghost(c))
}

proof fn contenders(q:Seq<Rmw<bool>>,first:int,last:int)
    requires chain(q,first,last),q[first].previous,
        forall|j:int| first<=j<=last ==> !(#[trigger] q[j]).next && q[j].order==Ordering::AcqRel,
    ensures (!q[last].previous)==(first<last),
        forall|i:int| first<=i<last ==> (#[trigger] q[i].previous <==> i==first)
            && q[last].end.contains(q[i].start),
{
    reveal(linked);
    if first<last {link(q[last-1],q[last]);}
    assert forall|i:int| first<=i<last implies (#[trigger] q[i].previous <==> i==first)
        && q[last].end.contains(q[i].start) by {
        if first<i {link(q[i-1],q[i]);}
        visible(q,i,last);
    }
}
}
