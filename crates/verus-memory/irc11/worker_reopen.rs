// A join withdrawal captures a worker before result publication but
// executes wake only after retirement. No wake debt delays reuse. The
// next successful publication follows the pop in the same open FIFO.
include!("worker_seal.rs");
verus! {
spec fn reopens(r:Round,t:Tail,c:Rmw<u64>)->bool {
    let last=r.f.q[r.last];
    &&& escaped(t,r.finish)
    &&& t.new_gate.start.contains(r.finish.end)
    &&& adjacent(last,c) && valid(c) && c.order==commit()
    &&& c.start.contains(t.new_gate.end)
    &&& spec_u64_to_le_bytes(last.next)[7]<8
    &&& c.next==bytes::planned(c.previous,r.byte)
}

proof fn fresh_append(b:Seq<u8>,id:u8)
    requires b.no_duplicates(),!b.contains(id),
    ensures b.push(id).no_duplicates(),
{
    let a=b.push(id);
    assert forall|i:int,j:int|0<=i<a.len() && 0<=j<a.len() && i!=j
        implies #[trigger] a[i]!=#[trigger] a[j] by {
        if i<b.len() {assert(b.contains(b[i]));}
        if j<b.len() {assert(b.contains(b[j]));}
    }
}

proof fn room_after_pop(r:Round,t:Tail,c:Rmw<u64>,w:u64,initial_word:u64)
    requires dispatched(r),first(r.initial,initial_word,r.byte),reopens(r,t,c),w==c.previous,
    ensures between(r.retired,initial(r.retired.generation+1),Event::Reuse),
        spec_u64_to_le_bytes(w)[7]<7,rows(w).push(r.byte).no_duplicates(),w==r.f.q[r.last].next,
{
    reveal(linked);
    live_dispatch(r,initial_word);
    let f=r.f;
    let j=r.last;
    let last=f.q[j];
    derive(f,j);
    let i=selection(f,r.byte,j);
    pop_state(f,j,r.byte);
    headers(f,j);
    assert(transition(last,f.ops[j],f.wakes[j]));
    link(last,c);
    room_in_word(last.previous,w,r.byte);
    fresh_append(rows(w),r.byte);
}

proof fn room_in_word(before:u64,after:u64,id:u8)
    requires spec_u64_to_le_bytes(before)[7]<16,spec_u64_to_le_bytes(after)[7]<8,
        rows(before)==seq![id]+rows(after),
    ensures spec_u64_to_le_bytes(after)[7]<7,
{
    spec_u64_to_le_bytes_to_open(before);
    spec_u64_to_le_bytes_to_open(after);
    assert(rows(before).len()<=7);
    assert(rows(after).len()<7);
}

fn post_again(prior:u8,new:u8,w:u64,cas:Result<u64,u64>,initial_word:u64,
        due:Option<u8>,Ghost(r):Ghost<Round>,Ghost(t):Ghost<Tail>,Ghost(c):Ghost<Rmw<u64>>)
        ->(out:(Option<u8>,Result<(),SendError>))
    requires dispatched(r),first(r.initial,initial_word,r.byte),reopens(r,t,c),
        prior==t.g[t.last].previous,new==t.new_gate.previous,
        due==Some(r.byte),w==c.previous,cas==Ok(w),
    ensures out.0.is_none(),out.1.is_ok(),
        between(r.retired,initial(r.retired.generation+1),Event::Reuse),
        rows(c.next)==rows(r.f.q[r.last].next).push(r.byte),
        rows(c.next).no_duplicates(),c.end.contains(r.finish.end),
        t.g[t.last].end.contains(r.finish.start),
{
    proof {room_after_pop(r,t,c,w,initial_word);}
    let (late,fresh)=signal_both(prior,new,due.unwrap(),Ghost(t),Ghost(r.finish));
    let id=fresh.unwrap();
    let candidate=bytes::candidate(w,id);
    assert(candidate!=w);
    let sent=commit_send(w,id,Some(cas),Ghost(Some(c)),Ghost(t.new_gate.end));
    proof {
        let g=t.new_gate;
        ThreadView::contains_strict_contains(g.end,g.op.intermediate_thread_view);
        ThreadView::contains_trans(g.end,g.op.intermediate_thread_view,g.start);
        ThreadView::contains_trans(g.end,g.start,r.finish.end);
        ThreadView::contains_trans(c.end,g.end,r.finish.end);
        assert(rows(w).push(id).no_duplicates());
    }
    (if cfg!(revive_control) {due} else {late},sent)
}
}

verus! {
fn immediate_reuse<H,T,J>(cell:&PCell<Option<Cargo<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Cargo<T>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,handle:H,value:Option<T>,parent:Option<usize>,clean:bool,
        free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        prior:u8,new:u8,w:u64,cas:Result<u64,u64>,job:&mut Option<J>,replacement:J,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(a):Ghost<Admission>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(t):Ghost<Tail>,Ghost(c):Ghost<Rmw<u64>>)
        ->(out:(u8,u8,H,Option<T>,Option<usize>,Option<u8>,Result<(),SendError>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),old(job).is_none(),
        crossing(x,a,r),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,a.trace),
        admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        reopens(r,t,c),prior==t.g[t.last].previous,new==t.new_gate.previous,
        w==c.previous,cas==Ok(w),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==1u8<<x.origin.index,out.1==1u8<<a.trace.index,
        src.previous|out.0==x.origin.mask[x.origin.release].next,
        dst.previous|out.1==a.trace.mask[a.trace.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        a.trace.mask[a.next].end.contains(a.cleaned),
        out.2==handle,out.3==value,out.4==parent,out.5.is_none(),out.6.is_ok(),
        final(free)@==old(free)@.drop_last(),*final(live)==*old(live)+1,
        *final(count)==*old(count)+1,*final(job)==Some(replacement),
        roster(set.insert(old(free)@.last()),r.shard,capacity,final(free)@),
        between(r.retired,initial(r.retired.generation+1),Event::Reuse),
        rows(c.next)==rows(r.f.q[r.last].next).push(r.byte),
        rows(c.next).no_duplicates(),c.end.contains(r.finish.end),
        t.g[t.last].end.contains(r.finish.start),
{
    let (source,destination,owner,run,seen,rejected,wake,removed,due)=stolen_round(cell,
        Tracked(&mut *token),src,dst,handle,value,parent,false,true,true,clean,free,live,count,
        capacity,current,put,head,take,previous,Ghost(set),Ghost(r),Ghost(a),Ghost(stage),Ghost(x));
    assert(run && seen.is_none() && wake.is_none());
    let (id,_,byte)=reserve_slot(free,live,count,capacity,Ghost(set),Ghost(r.shard)).unwrap();
    assert(id==old(free)@.last() && due==Some(byte));
    *job=Some(replacement);
    let (late,sent)=post_again(prior,new,w,cas,current,due,Ghost(r),Ghost(t),Ghost(c));
    (source,destination,owner,rejected,removed,late,sent)
}
}
