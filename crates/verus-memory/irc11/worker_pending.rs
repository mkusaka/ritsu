// A scheduled poll returns Pending. The remote handle wins the next
// gate claim, then the owner receives that exact byte on the same FIFO.
include!("worker_count.rs");
verus! {
struct Resume {
    f:Flow,
    id:u8,
    old:int,
    put:int,
    take:int,
    enter:Rmw<u8>,
    waiting:Seat,
    active:Seat,
    finish:Rmw<u8>,
    retired:Seat,
}

spec fn resuming(r:Resume)->bool {
    let f=r.f;
    let b=r.id as int;
    let i=r.put;
    let j=r.take;
    let w=f.wakes[i];
    let start=w.gate[w.claim];
    let end=w.gate[w.begin];
    &&& 0<=r.old<i<j && r.id<7
    &&& physical(f,r.old) && physical(f,j)
    &&& pending_byte(f,r.id,i,j-1)
    &&& f.ops[r.old]==Change::Pop(r.id) && f.ops[j]==Change::Pop(r.id)
    &&& between(f.frames[r.old].post[b],r.waiting,Event::Begin(r.enter))
    &&& r.enter.start.contains(f.q[r.old].end)
    &&& adjacent(r.enter,start)
    &&& between(r.waiting,f.frames[i].pre[b],Event::Notify(start))
    &&& between(f.frames[j].post[b],r.active,Event::Begin(end))
    &&& end.start.contains(f.q[j].end)
    &&& between(r.active,r.retired,Event::Retire(r.finish))
    &&& adjacent(end,r.finish) && r.finish.start.contains(end.end)
}

proof fn repoll_cut(r:Resume)
    requires resuming(r),
    ensures r.f.frames[r.old].post[r.id as int].generation==r.f.frames[r.put].post[r.id as int].generation,
{
    let f=r.f;
    let id=r.id;
    let b=id as int;
    let i=r.put;
    assert(frame(f,i));
    let gap=f.frames[i].gaps[b];
    assert(cut(f.frames[i].pre[b],f.frames[i].post[b],id,f.ops[i]));
}

proof fn repoll_visibility(r:Resume)
    requires resuming(r),
    ensures r.finish.start.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
        r.f.wakes[r.put].gate[r.f.wakes[r.put].begin].end.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
{
    reveal(linked);
    let f=r.f;
    let id=r.id;
    let b=id as int;
    let i=r.put;
    let j=r.take;
    let w=f.wakes[i];
    let start=w.gate[w.claim];
    let end=w.gate[w.begin];
    derive(f,j);
    assert(frame(f,j));
    assert(transition(f.q[i],f.ops[i],w));
    assert(transition(f.q[j],f.ops[j],f.wakes[j]));
    owner_begin(w.gate,w.claim,w.begin,f.q,i,j);
    ThreadView::contains_trans(r.finish.start,end.end,start.start);
}

proof fn repoll_terminal(r:Resume)
    requires resuming(r),
    ensures !r.retired.draining,safe(r.active,false),!r.active.owed,
        r.f.frames[r.take].pre[r.id as int].generation==r.retired.generation,
{
    let f=r.f;
    let id=r.id;
    let b=id as int;
    let i=r.put;
    let j=r.take;
    let w=f.wakes[i];
    let start=w.gate[w.claim];
    let end=w.gate[w.begin];
    let k=selection(f,id,j);
    pop_state(f,j,id);
    derive(f,j);
    interleaved(f.frames[j].post[b],r.active,Event::Begin(end),false);
    interleaved(r.active,r.retired,Event::Retire(r.finish),false);
}

proof fn same_payload(r:Resume)
    requires resuming(r),
    ensures source(r.f.q,carries_byte(r.id),r.put,r.take),
        r.f.frames[r.old].post[r.id as int].generation==r.retired.generation,
        consumed(r.f,r.put,r.take)==rows(r.f.q[r.put].previous).len()+1<=7,
        !r.retired.draining,safe(r.active,false),!r.active.owed,
        r.finish.start.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
{
    reveal(linked);
    let f=r.f;
    let id=r.id;
    let i=r.put;
    let j=r.take;
    assert(physical(f,i));
    post_rank(f,id,i);
    matched_origin(f,id,i,j);
    receipt_rank(f,id,i,j);
    repoll_cut(r);
    repoll_visibility(r);
    repoll_terminal(r);
}
}

verus! {
fn repost_cancelled(wake:Option<u8>,prior:u8,current:u64,put:Result<u64,u64>,
        head:u64,take:Result<u64,u64>,Ghost(r):Ghost<Resume>)->(out:u8)
    requires resuming(r),wake==Some(r.id),current==r.f.q[r.put].previous,put==Ok(current),
        prior==r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].previous,
        head==r.f.q[r.take].previous,take==Ok(head),
    ensures out==r.id,source(r.f.q,carries_byte(r.id),r.put,r.take),
        r.f.frames[r.old].post[r.id as int].generation==r.retired.generation,
        consumed(r.f,r.put,r.take)==rows(r.f.q[r.put].previous).len()+1<=7,
        !r.retired.draining,safe(r.active,false),!r.active.owed,
        r.finish.start.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
{
    let ghost f=r.f;
    let ghost i=r.put;
    let ghost w=f.wakes[i];
    let ghost c=f.q[i];
    proof {
        same_payload(r);
        reveal(linked);
        derive(f,r.take);
        assert(transition(c,f.ops[i],w));
        assert(packed(c,f.ops[i]));
        assert(c.next!=c.previous);
    }
    let byte=wake.unwrap();
    let post=post_worker(prior);
    assert(post);
    let candidate=bytes::candidate(current,byte);
    assert(candidate!=current);
    let pushed=commit_send(current,byte,Some(put),Ghost(Some(c)),Ghost(w.gate[w.claim].end));
    assert(pushed.is_ok());
    take_owner(head,take,Ghost(f),Ghost(r.take)).unwrap()
}
}

include!("worker_trace.rs");

verus! {
// Other jobs can run between these two matching receives. The roster
// arguments describe the final owner cut, not a frozen global pool.
fn abort_pending<F,H,T>(early_upgrade:bool,embedded:bool,worker_first:bool,
        job:&mut Option<Payload<F>>,credit:&mut Option<usize>,handle:H,
        mut worker:Option<Option<u8>>,parent:Option<usize>,id:usize,capacity:usize,
        lane:usize,old_mask:u8,old_head:u64,old_take:Result<u64,u64>,prior:u8,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Resume>,Ghost(a):Ghost<Admission>)
        ->(out:(bool,H,Option<T>,Option<usize>,u8))
    requires old(job).is_some(),old(job).unwrap().live(),worker.is_some(),
        old(credit).is_some(),old(credit).unwrap()==lane as int*7+a.trace.index,
        reuse_after(a.trace,a.next),old_mask==a.trace.mask[a.trace.release].previous,
        a.trace.mask[a.trace.release].start.contains(a.cleaned),
        a.cleaned.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].begin].end),
        r.finish.start.contains(a.trace.mask[a.trace.release].end),
        resuming(r),old_head==r.f.q[r.old].previous,old_take==Ok(old_head),
        current==r.f.q[r.put].previous,put==Ok(current),
        prior==r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].previous,
        head==r.f.q[r.take].previous,take==Ok(head),previous==r.finish.previous,
        id%7==r.id,*old(live)>0,old(free)@.no_duplicates(),
        roster(set,(id/7) as usize,capacity,old(free)@),set.contains(id),set.len()==*old(count),
    ensures final(job).is_none(),final(credit).is_none(),
        task_rank(point(r,r.put-3))==15,task_rank(point(r,r.take+3))==0,
        forall|k:int|r.put-3<k<=r.take+3 ==> #[trigger] service_step(r,k),
        out.0 ==> early_upgrade,
        out.1==handle,out.2.is_none(),out.3==parent,
        old_mask|out.4==a.trace.mask[a.trace.release].next,
        a.trace.mask[a.next].end.contains(a.cleaned),
        a.trace.mask[a.next].end.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
        final(free)@==old(free)@.push(id),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),*final(count)+1==*old(count),
        source(r.f.q,carries_byte(r.id),r.put,r.take),
        r.f.frames[r.old].post[r.id as int].generation==r.retired.generation,
        consumed(r.f,r.put,r.take)<=7,
        r.finish.start.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
{
    let registry=counter::bind(job.as_ref().unwrap(),embedded);
    let (shard,byte)=routes::locate(id);
    let selected=take_owner(old_head,old_take,Ghost(r.f),Ghost(r.old)).unwrap();
    assert(selected==byte);
    let wake=reply::pending_abort(credit,&mut worker,byte);
    let gone=take_job(job,true);
    assert(gone.is_none() && job.is_some() && credit.is_some());
    let next=repost_cancelled(wake,prior,current,put,head,take,Ghost(r));
    assert(next==byte);
    let (position,result)=reply::resume_cancelled::<usize,T>(credit,&worker);
    job.as_mut().unwrap().retire();
    let (_,bit)=lane_release(position,old_mask,Ghost(a.trace),Ghost(lane));
    proof {
        sees_cleanup(a.trace,a.next,a.cleaned);
        repoll_visibility(r);
        let w=r.f.wakes[r.put];
        let issued=w.gate[w.claim].start;
        ThreadView::contains_trans(a.cleaned,w.gate[w.begin].end,issued);
        ThreadView::contains_trans(a.trace.mask[a.next].end,a.cleaned,issued);
    }
    let mut receipt=Some(handle);
    let (owner,seen,discard,waker,removed,due)=reply::publish(&mut receipt,worker,byte,
        result,false,false,true,parent);
    assert(discard.is_none() && removed.is_none() && due.is_none() && receipt.is_none());
    let empty=take_job(job,false).unwrap();
    let debt=guard_finish(previous,id,capacity,shard,live,free,count,Ghost(set),
        Ghost(r.active),Ghost(r.retired),Ghost(r.finish),Ghost(false));
    assert(!debt);
    proof {cancellation_trace(r);}
    proof {counter::same_storage(registry,old(job).unwrap(),empty);}
    let upgraded=counter::observer_lifetime(registry,empty,early_upgrade,worker_first);
    (upgraded,owner,seen,waker,bit)
}
}
