// A worker releases its admission lease before publishing the remote
// result. The next producer may reuse that lease before ticket cleanup.
include!("worker_remote.rs");
verus! {
struct Admission {
    trace:LeaseTrace,
    next:int,
    cleaned:ThreadView,
}

spec fn reuse_after(a:LeaseTrace,next:int)->bool {
    &&& holds(a) && chain(a.mask,a.claim,next) && a.release<next
    &&& acquired(a.mask[next],a.index)
    &&& forall|h:int|a.release<h<next ==> !granted(#[trigger] a.mask[h],available_bit(a.index))
}

spec fn paired(a:Admission,r:Round)->bool {
    let t=a.trace;
    let w=r.f.wakes[0];
    &&& reuse_after(t,a.next)
    &&& r.initial.gate.start.contains(t.mask[t.claim].end)
    &&& a.cleaned.contains(w.gate[w.begin].end)
    &&& t.mask[t.release].start.contains(a.cleaned)
    &&& r.finish.start.contains(t.mask[t.release].end)
}

proof fn carry_worker(a:Admission,r:Round,current:u64)
    requires dispatched(r),first(r.initial,current,r.byte),paired(a,r),
    ensures a.trace.mask[a.next].end.contains(a.cleaned),
        a.trace.mask[a.next].end.contains(a.trace.mask[a.trace.claim].end),
        source(a.trace.mask,available_bit(a.trace.index),a.trace.release,a.next),
{
    let t=a.trace;
    let w=r.f.wakes[0];
    assert(frame(r.f,0));
    assert(frame(r.f,r.last));
    owner_begin(w.gate,w.claim,w.begin,r.f.q,0,r.last);
    let begin=w.gate[w.begin].end;
    let claim=t.mask[t.claim].end;
    assert(begin.contains(r.initial.gate.start));
    ThreadView::contains_trans(begin,r.initial.gate.start,claim);
    ThreadView::contains_trans(a.cleaned,begin,claim);
    sees_cleanup(t,a.next,a.cleaned);
    ThreadView::contains_trans(t.mask[a.next].end,a.cleaned,claim);
}

fn atomic_round<H,T>(lane:usize,position:usize,prior:u8,handle:H,value:Option<T>,
        parent:Option<usize>,early:bool,abandoned:bool,before:bool,clean:bool,
        free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(a):Ghost<Admission>)
        ->(out:(usize,u8,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,Option<u8>))
    requires admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        early ==> value.is_none(),paired(a,r),
        prior==a.trace.mask[a.trace.release].previous,position==lane as int*7+a.trace.index,
    ensures final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        out.0==lane,out.1==1u8<<a.trace.index,prior&out.1==0,
        prior|out.1==a.trace.mask[a.trace.release].next,
        a.trace.mask[a.next].end.contains(a.cleaned),
        a.trace.mask[a.next].end.contains(a.trace.mask[a.trace.claim].end),
        source(a.trace.mask,available_bit(a.trace.index),a.trace.release,a.next),
        out.2==handle,out.3==!early,
        out.4==if !abandoned && clean {value} else {None},
        out.5==if abandoned || !clean {value} else {None},
        out.6==if abandoned && before {None} else {parent},
        out.7==if abandoned && before {parent} else {None},
        out.8==if abandoned && before && !early {Some(r.byte)} else {None},
{
    let ghost id=old(free)@.last();
    let mut job=Some(*free.last().unwrap());
    let mut credit=Some(position);
    let mut receipt=Some(handle);
    let slot=receive_first(free,live,count,capacity,current,put,head,take,Ghost(set),Ghost(r));
    let (shard,byte)=routes::locate(slot);
    let enter=observed_poll(false);
    assert(enter);
    let (released,result,worker,run)=reply::settle(&mut credit,byte,value,early);
    let (destination,bit)=lane_release(released,prior,Ghost(a.trace),Ghost(lane));
    proof {carry_worker(a,r,current);}
    let (owner,seen,rejected,wake,removed,due)=reply::publish(&mut receipt,worker,byte,result,abandoned,before,clean,parent);
    assert(credit.is_none() && receipt.is_none());
    let retired=take_job(&mut job,false).unwrap();
    assert(retired==slot && job.is_none());
    let debt=guard_finish(previous,slot,capacity,shard,live,free,count,Ghost(set.insert(id)),
        Ghost(r.after_begin),Ghost(r.retired),Ghost(r.finish),Ghost(false));
    proof {
        assert(!debt);
        assert(free@ =~= old(free)@);
        assert(set.insert(id).remove(id) =~= set);
    }
    (destination,bit,owner,run,seen,rejected,wake,removed,due)
}
}
