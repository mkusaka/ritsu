// A target probe can lose only to appends on this single-receiver
// word. Count both lost CAS attempts and successful predecessor pops.
include!("worker_receive_retry.rs");
mod probe {
    use vstd::prelude::*;
    include!("../../verus-async/proofs/shared/probe_progress.rs");
}
use probe::Search;

verus! {
spec fn searching(w:u64,id:u8)->Search {
    Search{ahead:rows(w).index_of(id) as nat,depth:rows(w).len(),selected:false}
}
spec fn selected_or_waiting(f:Flow,id:u8,j:int)->Search {
    if f.ops[j]==Change::Pop(id) {
        Search{ahead:0,depth:0,selected:true}
    } else {searching(f.q[j].next,id)}
}

proof fn probe_ready(f:Flow,id:u8,i:int,j:int)
    requires physical(f,j),pending_byte(f,id,i,j),
    ensures probe::valid(searching(f.q[j].next,id)),
{
    still_present(f,id,i,j);
    headers(f,j);
    spec_u64_to_le_bytes_to_open(f.q[j].next);
    assert(rows(f.q[j].next).len()<=7);
}

#[verifier::spinoff_prover]
proof fn hit_step(f:Flow,id:u8,i:int,j:int)
    requires physical(f,j),pending_byte(f,id,i,j-1),f.ops[j] is Pop,
    ensures probe::attempt()(searching(f.q[j].previous,id),selected_or_waiting(f,id,j)),
        probe::rank(selected_or_waiting(f,id,j))<probe::rank(searching(f.q[j].previous,id))<=13,
{
    reveal(linked);
    link(f.q[j-1],f.q[j]);
    probe_ready(f,id,i,j-1);
    derive(f,j);
    let c=f.q[j];
    assert(transition(c,f.ops[j],f.wakes[j]));
    let a=rows(c.previous);
    let b=rows(c.next);
    let pos=a.index_of(id);
    derive(f,j-1);
    still_present(f,id,i,j-1);
    assert(a.contains(id));
    assert(a.len()==b.len()+1);
    if f.ops[j]==Change::Pop(id) {
        assert(a[0]==id);
        at_position(c.previous,id,0);
    } else {
        assert(a[0]!=id && pos>0);
        assert(b[pos-1]==id);
        at_position(c.next,id,pos-1);
        probe_ready(f,id,i,j);
    }
    assert(probe::take(searching(c.previous,id),selected_or_waiting(f,id,j)));
    probe::decreases_on_attempt(searching(c.previous,id),selected_or_waiting(f,id,j));
}

spec fn producers(f:Flow,id:u8,i:int,b:int,j:int)->bool {
    &&& physical(f,j) && pending_byte(f,id,i,j) && i<=b<=j
    &&& forall|k:int|b<k<=j ==> #[trigger] f.ops[k] is Push
}

proof fn depth_growth(f:Flow,id:u8,i:int,b:int,j:int)
    requires producers(f,id,i,b,j),
    ensures searching(f.q[b].next,id).ahead==searching(f.q[j].next,id).ahead,
        rows(f.q[b].next).len()+j-b==rows(f.q[j].next).len(),
        f.q[j].op.load_timestamp==f.q[b].op.load_timestamp+(j-b),
    decreases j-b,
{
    reveal(linked);
    if b<j {
        depth_growth(f,id,i,b,j-1);
        let c=f.q[j];
        assert(f.ops[j] is Push);
        assert(adjacent(f.q[j-1],c));
        link(f.q[j-1],c);
        project_change(f,id,i,j);
        derive(f,j);
        assert(transition(c,f.ops[j],f.wakes[j]));
        assert(rows(c.previous).len()+1==rows(c.next).len());
    }
}

proof fn observation_index(f:Flow,b:int,j:int,t:nat,w:u64,msg:ThreadView)->(k:int)
    requires physical(f,j),0<=b<=j,f.q[b].op.load_timestamp+1<=t,
        f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
        f.q[j].after.hist().get(t)==Some((w,msg)),
    ensures b<=k<=j,f.q[k].op.load_timestamp+1==t,f.q[k].next==w,
    decreases j-b,
{
    reveal(linked);
    let c=f.q[j];
    assert(frame(f,j));
    let ts=c.op.load_timestamp+1;
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {j}
    else if b<j {observation_index(f,b,j-1,t,w,msg)}
    else {
        tip(f,j);
        assert(c.before.hist().contains_timestamp(t));
        j
    }
}
}

verus! {
spec fn raced_probe(f:Flow,id:u8,i:int,b:int,j:int,r:ScanLoad,a:retry::Attempt<u64>)->bool {
    &&& producers(f,id,i,b,j) && loaded(f,b,r) && r.index<=j
    &&& a.points==f.q[j].after && a.expected==r.word && a.start.contains(r.end)
    &&& retry::missed(a) && a.order==refresh_order()
}

#[verifier::spinoff_prover]
proof fn failed_load(f:Flow,id:u8,i:int,b:int,j:int,r:ScanLoad,a:retry::Attempt<u64>)
    requires raced_probe(f,id,i,b,j,r,a),
    ensures loaded(f,b,ScanLoad{start:a.start,end:a.end,index:j,word:a.actual,
            ts:a.op.load_timestamp,msg:a.op.load_message_view}),
        a.op.load_timestamp>r.ts>=f.q[b].op.load_timestamp+1,
        f.q[j].after.hist().get(r.ts)==Some((r.word,r.msg)),
        f.q[j].after.hist().get(a.op.load_timestamp)==Some((a.actual,a.op.load_message_view)),
{
    reveal(linked);
    synchronized(f,b,r.index,r.start,r.end,r.word,r.ts,r.msg);
    ThreadView::contains_trans(r.end,r.start,f.q[b].end);
    ThreadView::contains_trans(a.start,r.end,f.q[b].end);
    tip(f,r.index);
    tip(f,j);
    retained_timestamp(f,r.index,j,r.ts,r.word,r.msg);
    a.points.get_timestamp_loc(f.q[r.index].after,r.end);
    a.points.get_timestamp_monotonic(a.start,r.end);
    assert(a.op.load_timestamp>r.ts);
}

proof fn live_header(f:Flow,id:u8,i:int,k:int)
    requires physical(f,k),pending_byte(f,id,i,k),
    ensures spec_u64_to_le_bytes(f.q[k].next)[7]<16,
        spec_u64_to_le_bytes(f.q[k].next)[7]!=0,spec_u64_to_le_bytes(f.q[k].next)[7]!=8,
{
    headers(f,k);
    still_present(f,id,i,k);
    spec_u64_to_le_bytes_to_open(f.q[k].next);
    assert(rows(f.q[k].next).len()>0);
}

#[verifier::spinoff_prover]
proof fn miss_step(f:Flow,id:u8,i:int,b:int,j:int,r:ScanLoad,a:retry::Attempt<u64>)
    requires raced_probe(f,id,i,b,j,r,a),
    ensures probe::attempt()(searching(r.word,id),searching(a.actual,id)),
        probe::rank(searching(a.actual,id))<probe::rank(searching(r.word,id))<=13,
        spec_u64_to_le_bytes(r.word)[7]<16,spec_u64_to_le_bytes(r.word)[7]!=0,
        spec_u64_to_le_bytes(r.word)[7]!=8,
        loaded(f,b,ScanLoad{start:a.start,end:a.end,index:j,word:a.actual,
            ts:a.op.load_timestamp,msg:a.op.load_message_view}),
{
    reveal(linked);
    failed_load(f,id,i,b,j,r,a);
    let before=observation_index(f,b,j,r.ts,r.word,r.msg);
    let after=observation_index(f,b,j,a.op.load_timestamp,a.actual,a.op.load_message_view);
    depth_growth(f,id,i,b,before);
    depth_growth(f,id,i,b,after);
    assert(after>before);
    probe_ready(f,id,i,before);
    probe_ready(f,id,i,after);
    probe::decreases_on_attempt(searching(r.word,id),searching(a.actual,id));
    live_header(f,id,i,before);
}

// Execute the actual failed CAS branch. The returned observation can
// be reused as the next ScanLoad without a second initial load.
fn refresh_probe(mut word:u64,actual:u64,Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,
        Ghost(i):Ghost<int>,Ghost(b):Ghost<int>,Ghost(j):Ghost<int>,Ghost(r):Ghost<ScanLoad>,
        Ghost(a):Ghost<retry::Attempt<u64>>)->(out:u64)
    requires raced_probe(f,id,i,b,j,r,a),word==r.word,actual==a.actual,
    ensures out==actual,probe::attempt()(searching(r.word,id),searching(out,id)),
        probe::rank(searching(out,id))<probe::rank(searching(r.word,id))<=13,
        loaded(f,b,ScanLoad{start:a.start,end:a.end,index:j,word:out,
            ts:a.op.load_timestamp,msg:a.op.load_message_view}),
{
    proof {miss_step(f,id,i,b,j,r,a);}
    let next=bytes::take_candidate(word);
    let attempt=index_attempt!(word,next,word,Err::<u64,u64>(actual));
    let done=refresh_word!(word,attempt);
    assert(done.is_none());
    word
}
}

verus! {
// A later owner scan may see appends that occurred after the previous
// winning pop or first publication. Its starting rank cannot grow.
proof fn next_probe(f:Flow,id:u8,i:int,b:int,r:ScanLoad)
    requires producers(f,id,i,b,r.index),loaded(f,b,r),
    ensures ({
        let s=searching(f.q[b].next,id);
        let t=searching(r.word,id);
        &&& probe::valid(s) && probe::valid(t)
        &&& s==t || probe::attempt()(s,t)
        &&& probe::rank(t)<=probe::rank(s)<=13
    }),
{
    reveal(linked);
    synchronized(f,b,r.index,r.start,r.end,r.word,r.ts,r.msg);
    let k=observation_index(f,b,r.index,r.ts,r.word,r.msg);
    depth_growth(f,id,i,b,k);
    probe_ready(f,id,i,b);
    probe_ready(f,id,i,k);
    if k>b {probe::decreases_on_attempt(searching(f.q[b].next,id),searching(r.word,id));}
}

fn finish_probe(word:u64,cas:Result<u64,u64>,Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,
        Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)->(out:u8)
    requires physical(f,j),pending_byte(f,id,i,j-1),f.ops[j] is Pop,
        word==f.q[j].previous,cas==Ok(word),
    ensures selected_byte(f,j,out),probe::attempt()(searching(word,id),selected_or_waiting(f,id,j)),
        probe::rank(selected_or_waiting(f,id,j))<probe::rank(searching(word,id))<=13,
        (id==out)==selected_or_waiting(f,id,j).selected,
        id!=out ==> pending_byte(f,id,i,j),
{
    let received=take_owner(word,cas,Ghost(f),Ghost(j)).unwrap();
    proof {
        hit_step(f,id,i,j);
        if received!=id {
            assert forall|k:int|i<k<=j implies #[trigger] f.ops[k]!=Change::Pop(id) by {
                if k==j {assert(f.ops[k]==Change::Pop(received));}
            }
        }
    }
    received
}
}
