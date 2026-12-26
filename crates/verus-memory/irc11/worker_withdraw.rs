// The parent can take the wake while a user poll is running. If its
// notification wins before retirement but the packed send is delayed,
// result destruction and credit return must not free the worker seat.
include!("worker_priority.rs");

macro_rules! checked_wake {
    ($i:item $q:item $r:item fn publish_wake($v:ident:u8)->bool $body:block $debt:item) => {
        verus! {
            fn post_worker($v:u8)->(out:bool)
                ensures out==publishes($v),
            $body
        }
    }
}
gate_steps!(checked_wake);

verus! {
spec fn obligation(l:Late)->Rmw<u8> {
    let kick=l.f.wakes[l.put];
    kick.gate[kick.claim]
}

proof fn wake_origin(l:Late)
    requires delayed(l),
    ensures between(initial(l.seat.generation),l.seat,Event::Notify(obligation(l))),
        publishes(obligation(l).previous),l.close.end.contains(obligation(l).start),
        l.f.q[l.take].end.contains(obligation(l).end),
{
    reveal(linked);
    let w=l.f.wakes[l.put];
    assert(frame(l.f,l.put));
    assert(posted_byte(l.f.q[l.put],l.id,w));
    let c=obligation(l);
    assert(signal(c));
    assert((0u8|1u8)==1u8) by(bit_vector);
    assert(c.next==QUEUED);
    posted_late(l);
    retire_owed(w.gate,w.claim,w.begin);
    matched_origin(l.f,l.id,l.put,l.take);
}

fn due_worker(wake:Option<u8>,prior:u8,Ghost(l):Ghost<Late>)->(out:Option<u8>)
    requires delayed(l),wake==Some(l.id),prior==obligation(l).previous,
    ensures out==Some(l.id),l.close.end.contains(obligation(l).start),
        l.f.q[l.take].end.contains(obligation(l).end),
{
    proof {wake_origin(l);}
    if post_worker(if cfg!(withdrawn_gate_control) {RETIRED} else {prior}) {wake} else {None}
}

fn withdrawn_transfer<T,H,J>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,value:Option<T>,handle:H,observer:Option<usize>,clean:bool,
        job:&mut Option<J>,id:usize,capacity:usize,shard:usize,previous:u8,prior:u8,
        head:u64,take:Result<u64,u64>,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(l):Ghost<Late>,Ghost(stage):Ghost<Stage>,
        Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)->(out:(u8,u8,J,H,Option<T>,Option<usize>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        shipped(x,d),staged(stage,x),src.worker!=dst.worker,matches_lane(*src,x.origin),matches_lane(*dst,d),
        delayed(l),id==shard as int*7+l.id,previous==l.close.previous,prior==obligation(l).previous,
        head==l.f.q[l.take].previous,take==Ok(head),old(job).is_some(),
        roster(set,shard,capacity,old(free)@),set.contains(id),set.len()==*old(count),
        *old(live)>0,old(free)@.no_duplicates(),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        src.previous|out.0==x.origin.mask[x.origin.release].next,src.previous&out.0==0,
        dst.previous|out.1==d.mask[d.release].next,dst.previous&out.1==0,
        final(job).is_none(),out.2==old(job).unwrap(),out.3==handle,out.4==value,out.5==observer,
        *final(live)+1==*old(live),*final(count)+1==*old(count),
        final(free)@==old(free)@.push(id),final(free)@.no_duplicates(),
        source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        !l.f.frames[l.take].post[l.id as int].selected,
        l.close.end.contains(obligation(l).start),l.f.q[l.take].end.contains(obligation(l).end),
{
    let (packet,_,returned)=take_stolen(cell,Tracked(&mut *token),value,src,dst,
        Ghost(stage),Ghost(x),Ghost(d));
    let mut credit=Some(packet.credit);
    let mut receipt=Some(handle);
    let (_,byte)=routes::locate(id);
    assert(byte==l.id);
    let (released,result,worker,run)=reply::settle(&mut credit,byte,packet.outcome,false);
    let (_,bit)=lane_release(released.position,dst.previous,Ghost(d),Ghost(dst.lane));
    let (owner,seen,discard,wake,removed,due)=reply::publish(&mut receipt,worker,byte,result,true,true,clean,observer);
    assert(run && seen.is_none() && wake.is_none() && credit.is_none() && receipt.is_none());
    let owed=due_worker(due,prior,Ghost(l));
    assert(owed==Some(byte));
    let retired=late_round(job,id,capacity,shard,previous,head,take,free,live,count,Ghost(set),Ghost(l));
    (returned,bit,retired,owner,discard,removed)
}
}
