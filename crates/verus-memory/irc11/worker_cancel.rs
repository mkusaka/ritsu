// An AbortHandle store merges into the initial published gate burst.
// Recover the typed owner handle and return it for destruction unpolled.
include!("worker_round.rs");
use vstd::simple_pptr::PPtr;

verus! {
struct Cancel {
    stores:Seq<Abort>,
    init:nat,
    view:ThreadView,
    index:int,
    wake:int,
    before:ThreadView,
    after:ThreadView,
    time:nat,
    msg:ThreadView,
}

spec fn merged_on(w:Kick,c:Cancel,value:bool)->bool {
    let stores=c.stores;
    &&& 0<=c.index<stores.len()
    &&& stores[0].before.hist().is_singleton(c.init,(false,c.view))
    &&& forall|i:int|0<=i<stores.len() ==> posted(#[trigger] stores[i]) && c.init<stores[i].ts
    &&& forall|i:int|0<i<stores.len() ==> #[trigger] stores[i].before==stores[i-1].after
    &&& w.claim<c.wake<w.begin
    &&& w.gate[c.wake].start.contains(stores[c.index].end)
    &&& c.before.contains(w.gate[w.begin].end)
    &&& load_acquire(stores.last().after,c.before,c.after,value,c.time,c.msg)
}

spec fn merged_cancel(r:Round,c:Cancel,value:bool)->bool {
    &&& merged_on(r.f.wakes[0],c,value)
    &&& r.finish.start.contains(c.after)
}

proof fn merged_visibility(r:Round,c:Cancel,value:bool,current:u64)
    requires dispatched(r),first(r.initial,current,r.byte),merged_cancel(r,c,value),
    ensures !allowed(value),r.finish.start.contains(c.stores[c.index].start),
        c.time>=c.stores[c.index].ts,
{
    live_dispatch(r,current);
    let f=r.f;
    let w=f.wakes[0];
    let stores=c.stores;
    let a=stores[c.index];
    assert(frame(f,0));
    assert(frame(f,r.last));
    cancelled_in_burst(a,stores,c.index,c.init,c.view,w.gate,w.claim,c.wake,w.begin,
        f.q,0,r.last,stores.last().after,c.before,c.after,c.msg,c.time,value);
    ThreadView::contains_trans(r.finish.start,c.after,a.start);
}

// The typed owning handle is movable. It need not move the pinned
// future it owns. PPtr witnesses the unique storage permission.
fn cancel_round<T>(owner:T,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,value:bool,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(c):Ghost<Cancel>)
        ->(out:(usize,T,bool))
    requires admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        merged_cancel(r,c,value),
    ensures final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        out.0==old(free)@.last(),out.1==owner,!out.2,
        source(r.f.q,carries_byte(r.byte),0,r.last),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        !r.retired.draining,r.finish.start.contains(c.stores[c.index].start),
{
    let (ptr,Tracked(perm))=PPtr::new(owner);
    let mut job=Some(ptr);
    proof {merged_visibility(r,c,value,current);}
    let (id,retired,poll)=round_trip(&mut job,free,live,count,capacity,current,put,head,take,
        previous,value,Ghost(set),Ghost(r));
    assert(job.is_none());
    (id,retired.into_inner(Tracked(perm)),poll)
}
}
