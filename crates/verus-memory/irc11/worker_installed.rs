// An owner publishes into an arbitrary active word before probing.
// Earlier successful probes already constitute a tick. With earlier
// misses, this word yields a real pop attempt, even after interference.
include!("worker_batch.rs");

verus! {
fn winning_offer(prior:u8,current:u64,put:Result<u64,u64>,byte:u8,
        Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>)
    requires physical(f,i),f.ops[i]==Change::Push(byte),current==f.q[i].previous,put==Ok(current),
        prior==f.wakes[i].gate[f.wakes[i].claim].previous,
    ensures rows(f.q[i].next)==rows(current).push(byte),
        f.q[i].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
{
    let ghost c=f.q[i];
    let ghost w=f.wakes[i];
    proof {
        reveal(linked);
        assert(valid(c));
        assert(frame(f,i));
        assert(packed(c,f.ops[i]));
        assert(posted_byte(c,byte,w));
        assert(rows(c.next).len()==rows(current).len()+1);
        assert(c.next!=current);
    }
    let send=post_worker(prior);
    assert(send);
    let next=bytes::candidate(current,byte);
    assert(next!=current);
    let result=commit_send(current,byte,Some(put),Ghost(Some(c)),Ghost(w.gate[w.claim].end));
    assert(result.is_ok());
}

fn install_pending(free:&mut Vec<usize>,regions:&mut Vec<usize>,extent:&mut usize,
        live:&mut usize,cap:usize,shards:usize,prior:u8,current:u64,put:Result<u64,u64>,
        Ghost(used):Ghost<Set<usize>>,Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(id):Ghost<u8>)
        ->(out:usize)
    requires partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        old(free)@.len()>0,*old(live)+old(free)@.len()<=cap,
        routes::covers(used,*old(extent)),*old(extent)<=shards,cap<=shards as int*7,
        physical(f,i),f.ops[i]==Change::Push(id),old(free)@.last() as int%7==id,
        current==f.q[i].previous,put==Ok(current),
        prior==f.wakes[i].gate[f.wakes[i].claim].previous,
    ensures out==old(free)@.last(),out<cap,final(free)@==old(free)@.drop_last(),
        final(free)@.no_duplicates(),*final(live)==*old(live)+1,
        *old(extent)<=*final(extent)<=shards,final(regions)@.len()==old(regions)@.len(),
        partition(used.insert(out),cap,final(free)@,final(regions)@),
        routes::covers(used.insert(out),*final(extent)),
        routes::occupied_regions(used.insert(out),final(regions)@),
        rows(f.q[i].next)==rows(current).push(id),
        f.q[i].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
{
    let (slot,_,byte)=grow_partition(cap,shards,extent,live,free,regions,Ghost(used)).unwrap();
    assert(used.insert(slot).contains(slot));
    assert(slot<cap);
    assert(byte==id);
    winning_offer(prior,current,put,byte,Ghost(f),Ghost(i));
    slot
}
}

verus! {
fn active_tick(free:&mut Vec<usize>,regions:&mut Vec<usize>,extent:&mut usize,live:&mut usize,
        cap:usize,shards:usize,cursor:usize,last:usize,prior:u8,current:u64,put:Result<u64,u64>,
        mut observed:u64,take:Result<u64,u64>,Ghost(used):Ghost<Set<usize>>,
        Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(id):Ghost<u8>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,Ghost(ts):Ghost<nat>,
        Ghost(msg):Ghost<ThreadView>)->(out:(usize,Result<u8,u64>))
    requires partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        old(free)@.len()>0,*old(live)+old(free)@.len()<=cap,
        routes::covers(used,*old(extent)),*old(extent)<=shards,cap<=shards as int*7,
        shards<=old(regions)@.len()*8,cursor==0 || cursor<*old(extent),
        physical(f,j),pending_byte(f,id,i,j),old(free)@.last() as int%7==id,
        current==f.q[i].previous,put==Ok(current),
        prior==f.wakes[i].gate[f.wakes[i].claim].previous,
        start.contains(f.q[i].end),load_acquire(f.q[j].after,start,end,observed,ts,msg),
        take.is_ok() ==> take==Ok(observed),
    ensures out.0==old(free)@.last(),out.0<cap,final(free)@==old(free)@.drop_last(),
        final(free)@.no_duplicates(),*final(live)==*old(live)+1,
        partition(used.insert(out.0),cap,final(free)@,final(regions)@),
        rows(observed).contains(id),end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
        out.1.is_ok()==take.is_ok(),
        match out.1 {
            Ok(b)=>rows(observed)==seq![b]+rows(bytes::taken(observed)),
            Err(retry)=>take==Err::<u64,u64>(retry),
        },
{
    proof {reveal(linked);}
    let slot=install_pending(free,regions,extent,live,cap,shards,prior,current,put,
        Ghost(used),Ghost(f),Ghost(i),Ghost(id));
    assert(used.insert(slot).contains(slot));
    assert(cursor<*extent);
    let occupied=last<cap && !free_member(free,last);
    let (_,next)=pending_scan(*extent,free.len(),cap,last,occupied,false,cursor,slot,
        regions,observed,Ghost(used.insert(slot)),Ghost(f),Ghost(i),Ghost(j),Ghost(id),
        Ghost(start),Ghost(end),Ghost(ts),Ghost(msg));
    proof {
        ThreadView::contains_trans(end,f.q[i].end,f.wakes[i].gate[f.wakes[i].claim].end);
        nonempty(f,id,i,j,start,end,observed,ts,msg);
    }
    let attempt=index_attempt!(observed,next,observed,take);
    if let Some(before)=refresh_word!(observed,attempt) {
        let b=vstd::bytes::u64_to_le_bytes(before);
        let result=receive_status([b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7]]);
        (slot,Ok(result.unwrap()))
    } else {
        (slot,Err(observed))
    }
}
}
