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

verus! {
// A synchronized close between source release and installation leads
// directly into cancellation. Neither the first ticket nor a poll occurs.
#[verifier::spinoff_prover]
fn cancel_after_transfer<F,H>(cell:&PCell<Option<Cargo<Payload<F>>>>,
        Tracked(token):Tracked<&mut PointsTo<Option<Cargo<Payload<F>>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,lease:Payload<F>,handle:H,
        parent:Option<usize>,abandoned:bool,before:bool,clean:bool,
        word:u64,Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>,
        Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(j):Ghost<int>,Ghost(init):Ghost<ThreadView>,
        Ghost(r):Ghost<ClosedInbox>)->(out:(Payload<F>,H,bool,Option<usize>,Option<usize>,u8,u8))
    requires cell.id()==old(token).id(),old(token).value().is_none(),lease.live(),
        shipped(x,d),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,d),
        first_close(q,j,init),r.points==q[j].after,r.before.contains(q[j].end),
        load_acquire(r.points,r.before,r.after,word,r.timestamp,r.msg),
        r.before.contains(x.origin.mask[x.origin.release].end),d.mask[d.release].start.contains(r.after),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0.owns(),out.0.body==lease.body,out.0.perm@.value().is_none(),
        out.1==handle,!out.2,
        out.3==if abandoned && before {None} else {parent},
        out.4==if abandoned && before {parent} else {None},
        src.previous|out.5==x.origin.mask[x.origin.release].next,
        dst.previous|out.6==d.mask[d.release].next,
        out.5==1u8<<x.origin.index,out.6==1u8<<d.index,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        d.mask[d.release].start.contains(x.initialized),
        d.mask[d.release].start.contains(x.empty.end),
        d.mask[d.release].start.contains(q[j].end),
{
    let (task,_,returned)=take_stolen(cell,Tracked(&mut *token),Some(lease),src,dst,
        Ghost(stage),Ghost(x),Ghost(d));
    proof {
        callback_seal(q,j,init,r,word);
        reject_visible(r,word,x,d);
        ThreadView::contains_trans(d.mask[d.release].start,r.after,q[j].end);
    }
    let bytes=vstd::bytes::u64_to_le_bytes(word);
    let job=accept_claim(Some(task),bytes[7]>=8).err().unwrap().unwrap();
    let Payload{body,perm}=job.outcome.unwrap();
    let mut credit=Some(job.credit.position);
    let mut receipt=Some(handle);
    let early=!cfg!(poll_rejected_transfer_control);
    let (perm,owner,run,seen,rejected,wake,removed,due,bit)=reply::finish_body(
        body,perm,&mut credit,&mut receipt,0,None::<()>,Some(None),early,abandoned,before,clean,
        parent,dst.previous,Ghost(d),Ghost(dst.lane));
    assert(!run);
    assert(credit.is_none() && receipt.is_none());
    assert(seen.is_none() && rejected.is_none() && due.is_none());
    (Payload{body,perm},owner,run,wake,removed,returned,bit)
}
}

verus! {
// Compose packet initialization, cancellation and last-reference release
// with the same nonduplicable body permission. Counter histories remain
// caller inputs and the two final acquire witnesses are consumed here.
#[verifier::spinoff_prover]
fn reclaim_rejected_transfer<F,H>(cell:&PCell<Option<Cargo<Payload<F>>>>,
        Tracked(token):Tracked<&mut PointsTo<Option<Cargo<Payload<F>>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,future:F,handle:H,
        parent:Option<usize>,abandoned:bool,before:bool,clean:bool,
        word:u64,Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>,
        Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(j):Ghost<int>,Ghost(init):Ghost<ThreadView>,
        Ghost(r):Ghost<ClosedInbox>,Tracked(s):Tracked<AcquireViewSeen>,
        Tracked(w):Tracked<AcquireViewSeen>,Ghost(strong):Ghost<CountHistory>,
        Ghost(weak):Ghost<CountHistory>,Ghost(worker):Ghost<int>,Ghost(anchor):Ghost<int>)
        ->(out:(H,bool,Option<usize>,Option<usize>,u8,u8,Tracked<ViewSeen>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        shipped(x,d),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,d),
        first_close(q,j,init),r.points==q[j].after,r.before.contains(q[j].end),
        load_acquire(r.points,r.before,r.after,word,r.timestamp,r.msg),
        r.before.contains(x.origin.mask[x.origin.release].end),d.mask[d.release].start.contains(r.after),
        counted(strong),counted(weak),
        strong.cuts[0].before.loc()!=weak.cuts[0].before.loc(),
        s@==strong.cuts[strong.last].acquire,w@==weak.cuts[weak.last].acquire,
        released_by(strong,worker,d.mask[d.release].start),released_by(weak,anchor,s@),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==handle,!out.1,
        out.2==if abandoned && before {None} else {parent},
        out.3==if abandoned && before {parent} else {None},
        src.previous|out.4==x.origin.mask[x.origin.release].next,
        dst.previous|out.5==d.mask[d.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        out.6@@.contains(x.initialized),out.6@@.contains(x.empty.end),out.6@@.contains(q[j].end),
        out.6@@==weak.cuts[weak.last].acquire,
        forall|c:Rmw<usize>|valid(c) && #[trigger] count_step(c)
            ==> !adjacent(strong.cuts[strong.last],c) && !adjacent(weak.cuts[weak.last],c),
{
    let lease=Payload::new(future);
    let (empty,owner,run,wake,removed,from,to)=cancel_after_transfer(
        cell,Tracked(&mut *token),src,dst,lease,handle,parent,abandoned,before,clean,
        word,Ghost(stage),Ghost(x),Ghost(d),Ghost(q),Ghost(j),Ghost(init),Ghost(r));
    let ghost cleaned=d.mask[d.release].start;
    let done=reclaim_after(empty,Tracked(s),Tracked(w),Ghost(strong),Ghost(weak),
        Ghost(worker),Ghost(anchor),Ghost(cleaned));
    proof {
        ThreadView::contains_trans(done@@,cleaned,x.initialized);
        ThreadView::contains_trans(done@@,cleaned,x.empty.end);
        ThreadView::contains_trans(done@@,cleaned,q[j].end);
    }
    (owner,run,wake,removed,from,to,done)
}
}
