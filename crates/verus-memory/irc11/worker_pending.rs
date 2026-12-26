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
