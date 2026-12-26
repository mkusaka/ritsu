// Arc-style last strong and last weak drops. The worker's cleared
// payload permission cannot be reclaimed before the implicit weak
// and every escaped handle have released their counts.
include!("worker_payload.rs");
include!("../proofs/support/release_fence.rs");
verus! {
struct CountHistory {
    cuts:Seq<Rmw<usize>>,
    last:int,
}
spec fn count_step(c:Rmw<usize>)->bool {
    &&& c.previous>0
    &&& ((c.previous==c.next+1 && c.order==Ordering::Release)
        || (c.next==c.previous+1 && (c.order==Ordering::Relaxed || c.order==Ordering::Acquire)))
}
spec fn counted(h:CountHistory)->bool {
    &&& chain(h.cuts,0,h.last)
    &&& h.cuts[0].previous==1 && h.cuts[h.last].next==0
    &&& forall|k:int|0<=k<=h.last ==> count_step(#[trigger] h.cuts[k])
}

proof fn terminal_count(h:CountHistory)
    requires counted(h),
    ensures h.cuts[h.last].previous==1,h.cuts[h.last].order==Ordering::Release,
        forall|k:int|0<=k<h.last ==> #[trigger] h.cuts[k].next>0,
        forall|c:Rmw<usize>|valid(c) && #[trigger] count_step(c) ==> !adjacent(h.cuts[h.last],c),
{
    reveal(linked);
    assert(count_step(h.cuts[h.last]));
    assert forall|k:int|0<=k<h.last implies #[trigger] h.cuts[k].next>0 by {
        assert(count_step(h.cuts[k+1]));
        link(h.cuts[k],h.cuts[k+1]);
    }
    assert forall|c:Rmw<usize>|valid(c) && #[trigger] count_step(c) implies !adjacent(h.cuts[h.last],c) by {
        if adjacent(h.cuts[h.last],c) {link(h.cuts[h.last],c);}
    }
}
}

verus! {
spec fn released_by(h:CountHistory,k:int,view:ThreadView)->bool {
    &&& 0<=k<=h.last
    &&& h.cuts[k].order==Ordering::Release
    &&& h.cuts[k].start.contains(view)
}

fn reclaim_after<F>(payload:Payload<F>,Tracked(s):Tracked<AcquireViewSeen>,
        Tracked(w):Tracked<AcquireViewSeen>,Ghost(strong):Ghost<CountHistory>,
        Ghost(weak):Ghost<CountHistory>,Ghost(worker):Ghost<int>,Ghost(anchor):Ghost<int>,
        Ghost(cleaned):Ghost<ThreadView>)->(out:Tracked<ViewSeen>)
    requires payload.owns(),payload.perm@.value().is_none(),counted(strong),counted(weak),
        strong.cuts[0].before.loc()!=weak.cuts[0].before.loc(),
        s@==strong.cuts[strong.last].acquire,w@==weak.cuts[weak.last].acquire,
        released_by(strong,worker,cleaned),released_by(weak,anchor,s@),
    ensures out@@.contains(cleaned),out@@==weak.cuts[weak.last].acquire,
        forall|k:int|0<=k<=strong.last && sends(#[trigger] strong.cuts[k])
            ==> out@@.contains(strong.cuts[k].start),
        forall|k:int|0<=k<=weak.last && sends(#[trigger] weak.cuts[k])
            ==> out@@.contains(weak.cuts[k].start),
        forall|c:Rmw<usize>|valid(c) && #[trigger] count_step(c)
            ==> !adjacent(strong.cuts[strong.last],c) && !adjacent(weak.cuts[weak.last],c),
{
    proof {
        terminal_count(strong);
        terminal_count(weak);
    }
    let seen=acquire_last::<usize>(Tracked(s),Ghost(strong.cuts),Ghost(strong.last));
    let done=acquire_last::<usize>(Tracked(w),Ghost(weak.cuts),Ghost(weak.last));
    proof {
        assert(sends(weak.cuts[anchor]));
        ThreadView::contains_trans(done@@,weak.cuts[anchor].start,seen@@);
        assert forall|k:int|0<=k<=strong.last && sends(#[trigger] strong.cuts[k])
            implies done@@.contains(strong.cuts[k].start) by {
            ThreadView::contains_trans(done@@,seen@@,strong.cuts[k].start);
        }
        assert(sends(strong.cuts[worker]));
        ThreadView::contains_trans(done@@,strong.cuts[worker].start,cleaned);
    }
    payload.reclaim();
    done
}
}
