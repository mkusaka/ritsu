// Track the exact latch modification order. The notification primitive
// itself is opaque, but its call site must follow the publishing swap.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/runtime/rescan_steps.rs");
use vstd::thread_view::{ViewSeen, ReleaseViewSeen};

verus! {
fn exchange(cell:&PAtomicWeakBool,publish:bool,
    Tracked(pt):Tracked<&mut AtomicPointsTo<bool>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<bool>)
    ->(out:(bool,Ghost<Rmw<bool>>,Ghost<Option<AtomicPointsTo<bool>>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,publish),
        out.0==value,out.2@==if publish {Some(*final(pt))} else {None},
        ({
            let c=out.1@;
            &&& valid(c) && c.order==if publish {Ordering::AcqRel} else {Ordering::Acquire}
            &&& c.previous==value && c.next==publish && c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@
        }),
{
    let tracked rel=ReleaseViewSeen::new();
    let ((previous,acquire,data),notify)=if publish {
        request_rescan!(cell,verus_exec_expr!(Ghost(Some(*pt))),
            verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *pt)))
    } else {
        (take_rescan!(cell,
            verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *pt))),Ghost(None))
    };
    let ghost c=Rmw{before:*old(pt),after:*pt,previous,next:publish,start:old(vs)@,end:vs@,
        release:rel@,acquire:acquire@@,op:data@,order:if publish {Ordering::AcqRel} else {Ordering::Acquire}};
    proof {extend(c,base,last,value);}
    (previous,Ghost(c),notify)
}

// Even if all unpark calls coalesce, the sole consumer receives each
// producer's release. An intervening empty take starts a new interval.
proof fn coalesced(q:Seq<Rmw<bool>>,first:int,last:int)
    requires chain(q,first,last),first<last,
        forall|i:int| first<=i<last ==> #[trigger] q[i].next && q[i].order==Ordering::AcqRel,
        !q[last].next,q[last].order==Ordering::Acquire,
    ensures q[last].previous,
        forall|i:int| first<=i<last ==> #[trigger] q[last].end.contains(q[i].start),
{
    reveal(linked);
    link(q[last-1],q[last]);
    assert forall|i:int| first<=i<last implies #[trigger] q[last].end.contains(q[i].start) by {
        visible(q,i,last);
    }
}
}
