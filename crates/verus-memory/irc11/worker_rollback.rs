// Inbox::publish may stage a task only to discover a closed lane.
// No ticket or destination lease exists. The producing thread owns
// both cell accesses and must retire the unstarted body itself.
include!("worker_horizon.rs");
verus! {
struct Refusal {
    lease:LeaseTrace,
    full:Publish,
    read:Probe,
    empty:Publish,
    check:ClosedInbox,
}

spec fn rollback_cut(x:Refusal,stage:Stage,word:u64)->bool {
    let s=x.lease;
    let c=x.check;
    &&& holds(s) && initialized_cell(stage,s,x.full)
    &&& c.before.contains(x.full.end)
    &&& load_acquire(c.points,c.before,c.after,word,c.timestamp,c.msg)
    &&& probe(x.read,x.full,false,c.after) && emptied(x.read,x.empty)
    &&& s.mask[s.release].start.contains(x.empty.end)
}
proof fn sole_producer(x:Refusal,stage:Stage,word:u64)
    requires rollback_cut(x,stage,word),
    ensures exchanged(stage.old,stage.write,x.full,true),exchanged(x.full,x.read,x.empty,false),
        x.lease.mask[x.lease.release].end.contains(x.full.start),
        x.lease.mask[x.lease.release].end.contains(x.empty.end),
{
    let s=x.lease;
    let claim=s.mask[s.claim];
    let release=s.mask[s.release];
    let c=x.check;
    must_win(stage.write,stage.old,true,claim.end);
    ThreadView::contains_trans(c.after,c.before,x.full.end);
    rollback(x.full,x.read,c.after);
    if let Probe::Success(read)=x.read {
        ThreadView::contains_trans(x.empty.start,read.end,x.full.start);
        ThreadView::contains_strict_contains(x.empty.end,x.empty.start);
        ThreadView::contains_trans(x.empty.end,x.empty.start,x.full.start);
    }
    reveal(linked);
    retained(release);
    ThreadView::contains_trans(release.end,release.start,x.empty.end);
    ThreadView::contains_trans(release.end,x.empty.end,x.full.start);
}

fn reclaim<T>(cell:&PCell<Option<T>>,Tracked(token):Tracked<&mut PointsTo<Option<T>>>,
        value:T,word:[u8;8],id:u8,local:bool,Ghost(p):Ghost<pick::Board>,
        Ghost(x):Ghost<Refusal>,Ghost(stage):Ghost<Stage>)->(out:Option<T>)
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        rollback_cut(x,stage,vstd::bytes::spec_u64_from_le_bytes(word@)),
        pick::initialized(word,p,id),pick::sealed(word),id==x.lease.index,
    ensures final(token).id()==cell.id(),final(token).value().is_none(),out==Some(value),
        !ticket(id)(vstd::bytes::spec_u64_from_le_bytes(word@)),
        x.lease.mask[x.lease.release].end.contains(x.full.start),
        x.lease.mask[x.lease.release].end.contains(x.empty.end),
{
    proof {sole_producer(x,stage,vstd::bytes::spec_u64_from_le_bytes(word@));}
    let previous=replace_owned(cell,Tracked(&mut *token),Some(value),Ghost(stage.old),
        Ghost(stage.write),Ghost(x.full));
    assert(previous.is_none());
    // A sealed word skips the CAS entirely. Even a miss placeholder
    // must produce an immediate rejection without issuing a ticket.
    let (next,sent)=offer_attempt(word,id,local,Err(0),Ghost(p));
    assert(sent==Ok::<bool,u64>(false));
    if cfg!(skip_rollback_control) {return previous;}
    replace_owned(cell,Tracked(&mut *token),None,Ghost(x.full),Ghost(x.read),Ghost(x.empty))
}
}

verus! {
fn refused_offer<T,H>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        value:T,handle:H,lane:&LaneReceipt,word:[u8;8],id:u8,local:bool,clean:bool,
        Ghost(p):Ghost<pick::Board>,Ghost(x):Ghost<Refusal>,Ghost(stage):Ghost<Stage>)
        ->(out:(T,H,u8))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        rollback_cut(x,stage,vstd::bytes::spec_u64_from_le_bytes(word@)),
        pick::initialized(word,p,id),pick::sealed(word),id==x.lease.index,matches_lane(*lane,x.lease),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==value,out.1==handle,out.2==1u8<<id,lane.previous&out.2==0,
        lane.previous|out.2==x.lease.mask[x.lease.release].next,
        !ticket(id)(vstd::bytes::spec_u64_from_le_bytes(word@)),
        x.lease.mask[x.lease.release].end.contains(x.full.start),
        x.lease.mask[x.lease.release].end.contains(x.empty.end),
{
    let position=lane_claim(lane.seen,lane.lane,Ghost(x.lease));
    let packet=Cargo{credit:Credit{worker:lane.worker,position},outcome:Some(value)};
    let returned=reclaim(cell,Tracked(&mut *token),packet,word,id,local,Ghost(p),Ghost(x),Ghost(stage)).unwrap();
    let mut receipt=Some(handle);
    let mut credit=Some(returned.credit);
    let (owned,cancelled)=reply::unstarted::<Credit,u8>(&mut credit);
    let body=returned.outcome.unwrap();
    let (_,bit)=lane_release(owned.position,lane.previous,Ghost(x.lease),Ghost(lane.lane));
    // The failed submit never returns its handle to the caller.
    let (owner,result,discard,wake,removed,due)=
        reply::publish(&mut receipt,Some(None),0,cancelled,true,false,clean,None);
    assert(result.is_none() && discard.is_none() && wake.is_none() && removed.is_none() && due.is_none());
    assert(credit.is_none() && receipt.is_none());
    (body,owner,bit)
}
}
