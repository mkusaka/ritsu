// A new job is initially signaled by the owner itself. The same slot
// can have earlier generations, each ending in a pop or a drained byte.
include!("worker_capacity.rs");
verus! {
proof fn previous_clear(c:Rmw<u64>,op:Change,w:Kick,id:u8)
    requires transition(c,op,w),(cfg!(forgot_pop_control) || op!=Change::Pop(id)),!rows(c.next).contains(id),
    ensures !rows(c.previous).contains(id),
{
    let a=rows(c.previous);
    let b=rows(c.next);
    if a.contains(id) {
        let i=a.index_of(id);
        match op {
            Change::Push(_)=>{assert(b[i]==id);assert(b.contains(id));},
            Change::Pop(tag)=>{
                assert(i>0 && b[i-1]==id);
                assert(b.contains(id));
            },
            _=>{},
        }
    }
}
spec fn started(f:Flow,j:int,init:ThreadView)->bool {
    &&& flow(f,j)
    &&& f.q[0].before.hist().is_singleton(f.q[0].op.load_timestamp,(0u64,init))
}
spec fn owner_seen(f:Flow,id:u8,j:int,start:ThreadView)->bool {
    forall|k:int|0<=k<=j && #[trigger] f.ops[k]==Change::Pop(id)
        ==> start.contains(f.q[k].end)
}

// The load cannot precede a pop carrying the target byte. Walk back
// from an outstanding append to the observed snapshot. A pop of any
// different byte preserves absence in the backward direction.
proof fn not_full(f:Flow,j:int,id:u8,init:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires id<7,started(f,j,init),!rows(f.q[j].next).contains(id),
        f.q[j].after.hist().get(t)==Some((w,msg)),
        forall|k:int|0<=k<=j && #[trigger] f.ops[k]==Change::Pop(id)
            ==> t>f.q[k].op.load_timestamp,
    ensures spec_u64_to_le_bytes(w)[7]!=7,
    decreases j,
{
    reveal(linked);
    let c=f.q[j];
    assert(frame(f,j));
    let ts=c.op.load_timestamp+1;
    derive(f,j);
    tip(f,j);
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {
        range(f,j);
        space(c.next,id);
    } else {
        assert(c.before.hist().contains_timestamp(t));
        assert(t<ts);
        previous_clear(c,f.ops[j],f.wakes[j],id);
        if j>0 {
            link(f.q[j-1],c);
            not_full(f,j-1,id,init,w,t,msg);
        } else {
            assert(w==0);
            spec_u64_to_le_bytes_to_open(w);
        }
    }
}

proof fn observing(f:Flow,j:int,id:u8,init:ThreadView,
        start:ThreadView,end:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires id<7,started(f,j,init),!rows(f.q[j].next).contains(id),
        owner_seen(f,id,j,start),load_acquire(f.q[j].after,start,end,w,t,msg),
    ensures spec_u64_to_le_bytes(w)[7]!=7,owner_seen(f,id,j,end),
{
    reveal(linked);
    tip(f,j);
    let pt=f.q[j].after;
    assert forall|k:int|0<=k<=j && #[trigger] f.ops[k]==Change::Pop(id)
        implies t>f.q[k].op.load_timestamp by {
        assert(frame(f,k));
        assert(flow(f,k));
        tip(f,k);
        let c=f.q[k];
        pt.get_timestamp_loc(c.after,c.end);
        pt.get_timestamp_monotonic(start,c.end);
    }
    assert forall|k:int|0<=k<=j && #[trigger] f.ops[k]==Change::Pop(id)
        implies end.contains(f.q[k].end) by {
        ThreadView::contains_trans(end,start,f.q[k].end);
    }
    not_full(f,j,id,init,w,t,msg);
}

proof fn pending_seat(f:Flow,j:int,id:u8,seat:Seat,gap:Gap)
    requires id<7,flow(f,j),connects(gap,f.frames[j].post[id as int],seat),seat.owed,
    ensures !rows(f.q[j].next).contains(id),
{
    derive(f,j);
    bridge(gap,f.frames[j].post[id as int],seat,gap.events.len() as int,
        rows(f.q[j].next).contains(id));
}

proof fn first_or_reused(f:Flow,j:int,id:u8,init:ThreadView,seat:Seat,gap:Gap,
        start:ThreadView,end:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires id<7,started(f,j,init),connects(gap,f.frames[j].post[id as int],seat),seat.owed,
        owner_seen(f,id,j,start),snapshot()==Ordering::Acquire,
        load_acquire(f.q[j].after,start,end,w,t,msg),
    ensures spec_u64_to_le_bytes(w)[7]!=7,owner_seen(f,id,j,end),
{
    pending_seat(f,j,id,seat,gap);
    observing(f,j,id,init,start,end,w,t,msg);
}

proof fn retry_admission(f:Flow,j:int,id:u8,init:ThreadView,seat:Seat,gap:Gap,
        a:retry::Attempt<u64>)
    requires id<7,started(f,j,init),connects(gap,f.frames[j].post[id as int],seat),seat.owed,
        owner_seen(f,id,j,a.start),retry::missed(a),a.order==refresh_order(),
        a.points==f.q[j].after,
    ensures spec_u64_to_le_bytes(a.actual)[7]!=7,owner_seen(f,id,j,a.end),
{
    pending_seat(f,j,id,seat,gap);
    observing(f,j,id,init,a.start,a.end,a.actual,a.op.load_timestamp,a.op.load_message_view);
}

proof fn unopened(pt:AtomicPointsTo<u64>,init:ThreadView,ts:nat,
        start:ThreadView,end:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires pt.hist().is_singleton(ts,(0u64,init)),load_acquire(pt,start,end,w,t,msg),
    ensures spec_u64_to_le_bytes(w)[7]!=7,
{
    assert(pt.hist().contains_timestamp(t));
    assert(w==0);
    assert(((w>>56)&255) as u8==0u8) by(bit_vector) requires w==0u64;
    spec_u64_to_le_bytes_to_open(w);
}
}

verus! {
// On a remote wake, the notifying thread sees the owner's prior pops
// through the gate reset. No intervening-append condition is needed.
proof fn owner_to_notifier(f:Flow,j:int,id:u8,owner:ThreadView,remote:ThreadView)
    requires owner_seen(f,id,j,owner),remote.contains(owner),
    ensures owner_seen(f,id,j,remote),
{
    assert forall|k:int|0<=k<=j && #[trigger] f.ops[k]==Change::Pop(id)
        implies remote.contains(f.q[k].end) by {
        ThreadView::contains_trans(remote,owner,f.q[k].end);
    }
}

proof fn rearmed(f:Flow,j:int,id:u8,init:ThreadView,seat:Seat,gap:Gap,
        g:Seq<Rmw<u8>>,reset:int,claim:int,
        start:ThreadView,end:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires id<7,started(f,j,init),connects(gap,f.frames[j].post[id as int],seat),seat.owed,
        chain(g,reset,claim),reset<claim,g[reset].order==begin_order(),g[reset].next==IDLE,
        g[claim].order==next_wake_order(),publishes(g[claim].previous),
        seat.publisher==Some(g[claim]),owner_seen(f,id,j,g[reset].start),
        start.contains(g[claim].end),load_acquire(f.q[j].after,start,end,w,t,msg),
    ensures spec_u64_to_le_bytes(w)[7]!=7,owner_seen(f,id,j,end),
{
    carry_reset(g,reset,claim);
    ThreadView::contains_trans(start,g[claim].end,g[reset].start);
    owner_to_notifier(f,j,id,g[reset].start,start);
    first_or_reused(f,j,id,init,seat,gap,start,end,w,t,msg);
}
}
