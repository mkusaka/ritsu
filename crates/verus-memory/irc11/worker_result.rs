// One accepted steal, from source lease to the destination inline
// outcome. The task carries a typed outcome witness and one credit.
include!("worker_cell.rs");
include!("../../ritsu/src/runtime/reply/transfer_steps.rs");
macro_rules! checked_transfer {
    (fn transfer_credit<C>($c:ident:&mut C,mut $v:ident:C)->C $body:block) => {
        verus! {
            fn transfer_credit<C>($c:&mut C,mut $v:C)->(out:C)
                ensures out==*old($c),*final($c)==$v,
            {
                if cfg!(keep_source_control) {return $v;}
                $body
            }
        }
    };
}
transfer_steps!(checked_transfer);
include!("../../ritsu/src/runtime/handoff_steps.rs");
macro_rules! checked_accept {
    (fn accept_claim<T>($job:ident:Option<T>,$closed:ident:bool)->Result<Option<T>,Option<T>>
        $body:block $legacy:item $legacy_pop:item $push:item $take:item) => {
        verus! {
            fn accept_claim<T>($job:Option<T>,$closed:bool)->(out:Result<Option<T>,Option<T>>)
                ensures out==if $closed {Err($job)} else {Ok($job)},
            {
                if cfg!(reopen_worker_control) {return Ok($job);}
                $body
            }
        }
    };
}
handoff_steps!(checked_accept);
verus! {
struct Credit {
    worker:usize,
    position:usize,
}
struct Cargo<T> {
    credit:Credit,
    outcome:Option<T>,
}
struct LaneReceipt {
    worker:usize,
    lane:usize,
    seen:u8,
    previous:u8,
}

spec fn matches_lane(c:LaneReceipt,t:LeaseTrace)->bool {
    &&& c.seen==t.mask[t.claim].previous
    &&& c.previous==t.mask[t.release].previous
    &&& c.lane as int*7+t.index<=usize::MAX
}

fn take_stolen<T>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        value:Option<T>,from:&LaneReceipt,new:&LaneReceipt,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)
        ->(out:(Cargo<T>,usize,u8))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        shipped(x,d),staged(stage,x),from.worker!=new.worker,
        matches_lane(*from,x.origin),matches_lane(*new,d),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0.outcome==value,out.0.credit.worker==new.worker,
        out.0.credit.position==new.lane as int*7+d.index,
        out.1==from.lane,out.2==1u8<<x.origin.index,
        from.previous&out.2==0,from.previous|out.2==x.origin.mask[x.origin.release].next,
        landed(x,d),source(x.ready,ticket(x.origin.index),x.put,x.steal),
{
    let src=lane_claim(from.seen,from.lane,Ghost(x.origin));
    let dst=lane_claim(new.seen,new.lane,Ghost(d));
    let packet=Cargo{credit:Credit{worker:from.worker,position:src},outcome:value};
    let mut task=handoff(cell,Tracked(&mut *token),packet,Ghost(stage),Ghost(x),Ghost(d));
    let source=transfer_credit(&mut task.credit,Credit{worker:new.worker,position:dst});
    assert(source.worker==from.worker);
    let (lane,bit)=lane_release(source.position,from.previous,Ghost(x.origin),Ghost(from.lane));
    (task,lane,bit)
}

fn stolen_round<H,T>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,handle:H,value:Option<T>,parent:Option<usize>,
        early:bool,abandoned:bool,before:bool,clean:bool,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        capacity:usize,current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(a):Ghost<Admission>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>)
        ->(out:(u8,u8,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,Option<u8>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        crossing(x,a,r),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,a.trace),
        admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        early ==> value.is_none(),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        out.0==1u8<<x.origin.index,out.1==1u8<<a.trace.index,
        src.previous&out.0==0,dst.previous&out.1==0,
        src.previous|out.0==x.origin.mask[x.origin.release].next,
        dst.previous|out.1==a.trace.mask[a.trace.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.reuse].end.contains(x.initialized),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        a.trace.mask[a.next].end.contains(a.cleaned),
        out.2==handle,out.3==!early,
        out.6==if abandoned && before {None} else {parent},
        out.7==if abandoned && before {parent} else {None},
        out.8==if abandoned && before && !early {Some(r.byte)} else {None},
        out.4==if !abandoned && clean {value} else {None},
        out.5==if abandoned || !clean {value} else {None},
{
    let (task,source,returned)=take_stolen(cell,Tracked(&mut *token),value,src,dst,
        Ghost(stage),Ghost(x),Ghost(a.trace));
    let claimed=accept_claim(Some(task),false);
    let task=claimed.ok().unwrap().unwrap();
    proof {start_stolen(x,a,r);}
    assert(source==src.lane && task.credit.worker==dst.worker);
    let (lane,bit,owner,run,seen,rejected,wake,removed,due)=atomic_round(dst.lane,task.credit.position,
        dst.previous,handle,task.outcome,parent,early,abandoned,before,clean,free,live,count,capacity,
        current,put,head,take,previous,Ghost(set),Ghost(r),Ghost(a));
    assert(lane==dst.lane);
    (returned,bit,owner,run,seen,rejected,wake,removed,due)
}
}
