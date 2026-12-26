// Single-root experiment. OS eventfd delivery is outside this proof.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/io/interrupt.rs");
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};

verus! {
fn exchange(cell:&PAtomicWeakBool,publish:bool,local:bool,
    Tracked(pt):Tracked<&mut AtomicPointsTo<bool>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<bool>)
    ->(out:(bool,Ghost<Rmw<bool>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,publish),
        out.0==if publish {!value && !local} else {value},
        ({
            let c=out.1@;
            &&& valid(c) && c.order==Ordering::AcqRel
            &&& c.previous==value && c.next==publish && c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@
        }),
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,acquire,data)=interrupt_swap!(cell,publish,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *pt)));
    let ghost c=Rmw{before:*old(pt),after:*pt,previous,next:publish,start:old(vs)@,end:vs@,
        release:rel@,acquire:acquire@@,op:data@,order:Ordering::AcqRel};
    proof {extend(c,base,last,value);}
    (if publish {needs_signal!(previous,local)} else {previous},Ghost(c))
}

// Between two owner claims, every wake while the owner is asleep is
// remote. Exactly the first one owes a write, even if writes are delayed.
proof fn sleeping(q:Seq<Rmw<bool>>,a:int,b:int)
    requires chain(q,a,b),a+1<b,!q[a].next,!q[b].next,
        forall|i:int| a<i<b ==> #[trigger] q[i].next,
        forall|i:int| a<=i<=b ==> #[trigger] q[i].order==Ordering::AcqRel,
    ensures q[b].previous,
        forall|i:int| a<i<b ==> (!#[trigger] q[i].previous <==> i==a+1)
            && q[b].end.contains(q[i].start),
{
    reveal(linked);
    link(q[b-1],q[b]);
    assert forall|i:int| a<i<b implies (!#[trigger] q[i].previous <==> i==a+1)
        && q[b].end.contains(q[i].start) by {
        link(q[i-1],q[i]);
        visible(q,i,b);
    }
}
}
