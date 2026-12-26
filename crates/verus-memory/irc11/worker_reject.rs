// A destination may close after a thief takes the payload and replaces
// its lease. No subsequent worker ticket, poll or reuse is required.
include!("worker_result.rs");
verus! {
struct ClosedInbox {
    points:AtomicPointsTo<u64>,
    before:ThreadView,
    after:ThreadView,
    timestamp:nat,
    msg:ThreadView,
}
spec fn refuses(c:ClosedInbox,w:u64,x:Theft,d:LeaseTrace)->bool {
    &&& c.before.contains(x.origin.mask[x.origin.release].end)
    &&& load_acquire(c.points,c.before,c.after,w,c.timestamp,c.msg)
    &&& spec_u64_to_le_bytes(w)[7]>=8
    &&& d.mask[d.release].start.contains(c.after)
}

// The close probe follows the source release. Returning the destination
// credit carries both the initialized task and source clearing views.
proof fn reject_visible(c:ClosedInbox,w:u64,x:Theft,d:LeaseTrace)
    requires shipped(x,d),landed(x,d),refuses(c,w,x,d),
    ensures d.mask[d.release].start.contains(x.initialized),
        d.mask[d.release].start.contains(x.empty.end),
{
    let s=x.origin;
    let released=s.mask[s.release].end;
    let view=d.mask[d.release].start;
    ThreadView::contains_trans(c.after,c.before,released);
    ThreadView::contains_trans(view,c.after,released);
    ThreadView::contains_trans(view,released,x.initialized);
    ThreadView::contains_trans(view,released,x.empty.end);
}

fn reject_stolen<H,T>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,payload:T,handle:H,observer:Option<usize>,abandon:bool,before:bool,
        clean:bool,word:u64,Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>,
        Ghost(c):Ghost<ClosedInbox>)->(out:(u8,u8,T,H,Option<usize>,Option<u8>,Option<usize>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        shipped(x,d),staged(stage,x),src.worker!=dst.worker,refuses(c,word,x,d),
        matches_lane(*src,x.origin),matches_lane(*dst,d),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==1u8<<x.origin.index,out.1==1u8<<d.index,
        src.previous&out.0==0,dst.previous&out.1==0,
        src.previous|out.0==x.origin.mask[x.origin.release].next,
        dst.previous|out.1==d.mask[d.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        d.mask[d.release].start.contains(x.initialized),
        d.mask[d.release].start.contains(x.empty.end),
        out.2==payload,out.3==handle,out.5.is_none(),
        out.4==if abandon && before {None} else {observer},
        out.6==if abandon && before {observer} else {None},
{
    let (task,source,returned)=take_stolen(cell,Tracked(&mut *token),Some(payload),src,dst,
        Ghost(stage),Ghost(x),Ghost(d));
    let bytes=vstd::bytes::u64_to_le_bytes(word);
    let rejected=accept_claim(Some(task),bytes[7]>=8);
    let job=rejected.err().unwrap().unwrap();
    let mut credit=Some(job.credit);
    let mut receipt=Some(handle);
    let (owned,cancelled)=reply::unstarted::<Credit,u8>(&mut credit);
    assert(owned.worker==dst.worker && credit.is_none());
    let dispose=job.outcome.unwrap();
    let (lane,bit)=lane_release(owned.position,dst.previous,Ghost(d),Ghost(dst.lane));
    proof {reject_visible(c,word,x,d);}
    let (owner,result,unused,wake,removed,due)=reply::publish(&mut receipt,Some(None),0,cancelled,abandon,before,clean,observer);
    assert(receipt.is_none() && unused.is_none() && due.is_none());
    (returned,bit,dispose,owner,wake,result,removed)
}
}
