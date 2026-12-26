// A release RMW followed by an acquire fence. The final operation
// need not contain an acquire load. Its acquire permission includes
// the entire RMW message chain, including intervening Relaxed clones.
use vstd::thread_view::{AcquireViewSeen,ViewSeen};
verus! {
fn acquire_last<T>(Tracked(view):Tracked<AcquireViewSeen>,
        Ghost(q):Ghost<Seq<Rmw<T>>>,Ghost(j):Ghost<int>)->(out:Tracked<ViewSeen>)
    requires chain(q,0,j),q[j].order==Ordering::Release,view@==q[j].acquire,
    ensures out@@==q[j].acquire,
        forall|k:int|0<=k<=j && sends(#[trigger] q[k]) ==> out@@.contains(q[k].start),
{
    proof {
        reveal(linked);
        assert forall|k:int|0<=k<=j && sends(#[trigger] q[k])
            implies view@.contains(q[k].start) by {
            carries(q,k,j);
            ThreadView::contains_trans(view@,q[j].op.store_message_view,q[k].start);
        }
    }
    if cfg!(omit_release_fence_control) {return Tracked(ViewSeen::new());}
    fence_acquire(Tracked(view))
}
}
