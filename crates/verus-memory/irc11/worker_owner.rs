// Owner::drop closes admission then drains its own tickets without
// claiming a second worker lease. Pinned entries remain drainable.
include!("worker_rollback.rs");
verus! {
fn closed_pop(b:[u8;8],cas:Result<u64,u64>,Ghost(p):Ghost<pick::Board>)
        ->(out:(u64,Result<Option<u8>,u64>))
    requires pick::live(b,p),pick::sealed(b),
        cas.is_ok() ==> cas==Ok::<u64,u64>(vstd::bytes::spec_u64_from_le_bytes(b@)),
    ensures match out.1 {
        Ok(Some(id))=>out.0==pick::shifted(vstd::bytes::spec_u64_from_le_bytes(b@)) && cas.is_ok() && id<7 && (b[0]==id || b[0]==id+128)
            && ticket(id)(vstd::bytes::spec_u64_from_le_bytes(b@)) && !ticket(id)(out.0)
            && rows(vstd::bytes::spec_u64_from_le_bytes(b@)).len()==rows(out.0).len()+1,
        Ok(None)=>rows(vstd::bytes::spec_u64_from_le_bytes(b@)).len()==0,
        Err(actual)=>cas==Err::<u64,u64>(actual),
    },
{
    let current=vstd::bytes::u64_from_le_bytes(&b);
    let (next,r)=pick::owner_edit(b,false,Ghost(p));
    let id=if cfg!(drop_pinned_control) && b[0]>=128 {None} else {r};
    let result=index_attempt!(current,next,id,cas);
    (next,result)
}

spec fn owner_cut(x:Theft,stage:Stage)->bool {
    &&& holds(x.origin) && staged(stage,x) && moved_slot(x)
    &&& x.origin.mask[x.origin.release].start.contains(x.empty.end)
}

proof fn draining_owner(x:Theft,stage:Stage)
    requires owner_cut(x,stage),
    ensures exchanged(stage.old,stage.write,x.full,true),
        exchanged(x.full,x.read,x.empty,false),
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.origin.release].end.contains(x.empty.end),
        x.origin.mask[x.origin.release].end.contains(x.initialized),
{
    reveal(linked);
    let s=x.origin;
    let release=s.mask[s.release];
    must_win(stage.write,stage.old,true,s.mask[s.claim].end);
    latest_grant(x.ready,ticket(s.index),0,x.put,x.steal);
    consume(x.full,x.read,x.ready,x.put,x.steal);
    if let Probe::Success(c)=x.read {
        ThreadView::contains_trans(c.end,x.full.start,x.initialized);
        ThreadView::contains_trans(x.empty.start,c.end,x.initialized);
        ThreadView::contains_strict_contains(x.empty.end,x.empty.start);
        ThreadView::contains_trans(x.empty.end,x.empty.start,x.initialized);
    }
    retained(release);
    ThreadView::contains_trans(release.end,release.start,x.empty.end);
    ThreadView::contains_trans(release.end,x.empty.end,x.initialized);
}
}

verus! {
spec fn closed_head(x:Theft,b:[u8;8])->bool {
    let id=x.origin.index;
    let c=x.ready[x.steal];
    &&& c.previous==vstd::bytes::spec_u64_from_le_bytes(b@)
    &&& rows(c.previous).len()>0 && c.next==pick::shifted(c.previous)
    &&& (b[0]==id || b[0]==id+128)
}

fn claim_closed(b:[u8;8],current:u64,Ghost(p):Ghost<pick::Board>,Ghost(x):Ghost<Theft>)
        ->(id:u8)
    requires pick::live(b,p),pick::sealed(b),probe_context(x),holds(x.origin),
        closed_head(x,b),current==x.ready[x.steal].previous,
    ensures id==x.origin.index,moved_slot(x),
        rows(x.ready[x.steal].previous).len()==rows(x.ready[x.steal].next).len()+1,
{
    let (_,result)=closed_pop(b,Ok(current),Ghost(p));
    let ticket=result.unwrap().unwrap();
    proof {successful_claim(x.origin.mask[x.origin.claim],x.origin.index);}
    ticket
}

fn drain_closed<T,H>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        payload:T,handle:H,lane:&LaneReceipt,b:[u8;8],current:u64,observer:Option<usize>,
        abandon:bool,before:bool,clean:bool,Ghost(p):Ghost<pick::Board>,
        Ghost(x):Ghost<Theft>,Ghost(stage):Ghost<Stage>)->(out:(T,H,u8,Option<usize>,Option<usize>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        holds(x.origin),staged(stage,x),probe_context(x),matches_lane(*lane,x.origin),
        x.origin.mask[x.origin.release].start.contains(x.empty.end),
        pick::live(b,p),pick::sealed(b),closed_head(x,b),current==x.ready[x.steal].previous,
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==payload,out.1==handle,out.2==1u8<<x.origin.index,
        lane.previous&out.2==0,lane.previous|out.2==x.origin.mask[x.origin.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.origin.release].end.contains(x.empty.end),
        x.origin.mask[x.origin.release].end.contains(x.initialized),
        out.3==if abandon && before {None} else {observer},
        out.4==if abandon && before {observer} else {None},
        rows(current).len()==rows(x.ready[x.steal].next).len()+1,
{
    let position=lane_claim(lane.seen,lane.lane,Ghost(x.origin));
    let task=Cargo{credit:Credit{worker:lane.worker,position},outcome:Some(payload)};
    let id=claim_closed(b,current,Ghost(p),Ghost(x));
    proof {draining_owner(x,stage);}
    let previous=replace_owned(cell,Tracked(&mut *token),Some(task),Ghost(stage.old),Ghost(stage.write),Ghost(x.full));
    assert(previous.is_none());
    let returned=replace_owned(cell,Tracked(&mut *token),None,Ghost(x.full),Ghost(x.read),Ghost(x.empty)).unwrap();
    let mut receipt=Some(handle);
    let mut credit=Some(returned.credit);
    let (owned,cancelled)=reply::unstarted::<Credit,u8>(&mut credit);
    let body=returned.outcome.unwrap();
    let (_,bit)=lane_release(owned.position,lane.previous,Ghost(x.origin),Ghost(lane.lane));
    let (owner,result,discard,wake,removed,due)=
        reply::publish(&mut receipt,Some(None),0,cancelled,abandon,before,clean,observer);
    assert(result.is_none() && discard.is_none() && due.is_none());
    assert(credit.is_none() && receipt.is_none());
    (body,owner,bit,wake,removed)
}
}
