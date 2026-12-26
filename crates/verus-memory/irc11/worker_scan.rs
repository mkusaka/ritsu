// Connect the worker's occupied-slot scan to an Acquire observation in
// its target word. Other words may end the tick earlier. A racing writer
// may force a retry, but the synchronized worker cannot see an empty word.
include!("worker_pending.rs");

verus! {
proof fn snapshot_header(f:Flow,i:int,j:int,t:nat,w:u64,msg:ThreadView)
    requires physical(f,j),0<=i<=j,f.q[i].op.load_timestamp+1<=t,
        f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
        f.q[j].after.hist().get(t)==Some((w,msg)),
    ensures spec_u64_to_le_bytes(w)[7]<16,
    decreases j-i,
{
    reveal(linked);
    let c=f.q[j];
    assert(frame(f,j));
    let ts=c.op.load_timestamp+1;
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {
        headers(f,j);
    } else if i<j {
        snapshot_header(f,i,j-1,t,w,msg);
    } else {
        tip(f,j);
        assert(c.before.hist().contains_timestamp(t));
    }
}

fn pending_scan(extent:usize,free:usize,capacity:usize,last:usize,live:bool,draining:bool,
        cursor:usize,slot:usize,regions:&Vec<usize>,w:u64,Ghost(used):Ghost<Set<usize>>,
        Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(id):Ghost<u8>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,Ghost(t):Ghost<nat>,
        Ghost(msg):Ghost<ThreadView>)->(out:(usize,u64))
    requires routes::covers(used,extent),used.contains(slot),free+used.len()==capacity,
        cursor<extent,(live||draining)==used.contains(last),
        routes::occupied_regions(used,regions@),extent<=regions@.len()*8,
        slot as int%7==id,physical(f,j),pending_byte(f,id,i,j),start.contains(f.q[i].end),
        load_acquire(f.q[j].after,start,end,w,t,msg),
    ensures out.0<extent,out.0 as int*7+id==slot,
        rows(w).contains(id),end.contains(f.q[i].end),
        out.1==bytes::taken(w),out.1!=w,rows(w).len()==rows(out.1).len()+1,
        rows(w)==seq![spec_u64_to_le_bytes(w)[0]]+rows(out.1),
{
    let shard=routes::reach_pending(extent,free,capacity,last,live,draining,cursor,slot,
        regions,Ghost(used));
    proof {
        nonempty(f,id,i,j,start,end,w,t,msg);
        synchronized(f,i,j,start,end,w,t,msg);
        snapshot_header(f,i,j,t,w,msg);
    }
    let next=bytes::take_candidate(w);
    (shard,next)
}
}

verus! {
// When the target probe wins, the selected byte can be a stale or
// a live predecessor. Both decrement the pending target's service rank.
fn scan_win(extent:usize,capacity:usize,last:usize,live:bool,last_draining:bool,
        cursor:usize,slot:usize,regions:&Vec<usize>,w:u64,cas:Result<u64,u64>,
        draining:&mut bool,free:&mut Vec<usize>,Ghost(used):Ghost<Set<usize>>,
        Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(id):Ghost<u8>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,Ghost(t):Ghost<nat>,
        Ghost(msg):Ghost<ThreadView>)->(out:(usize,bool))
    requires routes::covers(used,extent),used.contains(slot),old(free)@.len()+used.len()==capacity,
        cursor<extent,(live||last_draining)==used.contains(last),
        routes::occupied_regions(used,regions@),extent<=regions@.len()*8,
        slot as int%7==id,pending_byte(f,id,i,j-1),start.contains(f.q[i].end),
        load_acquire(f.q[j-1].after,start,end,w,t,msg),
        mapped(f,j,(slot as int/7) as usize,capacity,old(free)@,*old(draining)),
        w==f.q[j].previous,cas==Ok(w),
    ensures final(free)@.no_duplicates(),!*final(draining),out.0<capacity,
        final(free)@==if out.1 {old(free)@.push(out.0)} else {old(free)@},
        phase::owner_service()(projected(w,id),receipt_turn(f,id,j)),
        phase::rank(receipt_turn(f,id,j))+1==phase::rank(projected(w,id)),
        (out.0==slot)==(receipt_turn(f,id,j)==Turn::Claimed),
        out.0!=slot ==> pending_byte(f,id,i,j),
        exists|b:u8| #[trigger] selected_byte(f,j,b) && out.0==(slot as int/7)*7+b
            && out.1==!f.frames[j].post[b as int].selected,
{
    proof {reveal(linked);}
    let (shard,next)=pending_scan(extent,free.len(),capacity,last,live,last_draining,cursor,slot,
        regions,w,Ghost(used),Ghost(f),Ghost(i),Ghost(j-1),Ghost(id),
        Ghost(start),Ghost(end),Ghost(t),Ghost(msg));
    let out=recycle_worker(w,cas,shard,capacity,draining,free,Ghost(f),Ghost(j));
    proof {
        assert(packed(f.q[j],f.ops[j]));
        assert(f.q[j].next==next);
        project_change(f,id,i,j);
        let b=choose|b:u8| #[trigger] selected_byte(f,j,b) && out.0==shard as int*7+b
            && out.1==!f.frames[j].post[b as int].selected
            && !f.frames[j].post[b as int].draining && !f.frames[j].post[b as int].owed
            && !rows(f.q[j].next).contains(b);
        assert(f.ops[j]==Change::Pop(b));
        if out.0!=slot {
            assert forall|k:int|i<k<=j implies #[trigger] f.ops[k]!=Change::Pop(id) by {
                if k==j {assert(b!=id);}
            }
        }
    }
    out
}
}
