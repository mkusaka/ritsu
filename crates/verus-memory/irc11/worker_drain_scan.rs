// Delayed posting leaves the slot quarantined. The same physical
// cursor can find that word even after the last live job is gone.
// An immediate replacement takes the exact slot returned by the pop.
include!("worker_grow.rs");
verus! {
proof fn unique_regions(used:Set<usize>,cap:usize,free:Seq<usize>,a:Seq<usize>,b:Seq<usize>)
    requires partition(used,cap,free,a),partition(used,cap,free,b),a.len()==b.len(),
    ensures a==b,
{
    assert(a =~= b);
}

proof fn delayed_snapshot(l:Late,id:usize,free:Seq<usize>,capacity:usize)
    requires delayed(l),id as int%7==l.id,id<capacity,!free.contains(id),free.no_duplicates(),
    ensures mapped(l.f,l.take,(id as int/7) as usize,capacity,free,true),
        pending_byte(l.f,l.id,l.put,l.take-1),receipt_turn(l.f,l.id,l.take)==Turn::Claimed,
        source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        !l.f.frames[l.take].post[l.id as int].selected,
{
    let f=l.f;
    let j=l.take;
    exact_late(l);
    reveal(linked);
    assert forall|k:u8| #[trigger] selected_byte(f,j,k) implies {
        let index=(id as int/7)*7+k;
        &&& index<capacity && !free.contains(index as usize)
        &&& f.frames[j].pre[k as int].draining
    } by {assert(k==l.id);}
}

fn drain_scan<T>(job:&mut Option<T>,replacement:T,cap:usize,shards:usize,extent:&mut usize,
        free:&mut Vec<usize>,live:&mut usize,regions:&mut Vec<usize>,cursor:usize,
        id:usize,previous:u8,head:u64,take:Result<u64,u64>,Ghost(used):Ghost<Set<usize>>,
        Ghost(l):Ghost<Late>,Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,
        Ghost(ts):Ghost<nat>,Ghost(msg):Ghost<ThreadView>)->(out:T)
    requires delayed(l),id as int%7==l.id,previous==l.close.previous,
        head==l.f.q[l.take].previous,take==Ok(head),old(job).is_some(),
        start.contains(l.f.q[l.put].end),
        load_acquire(l.f.q[l.take-1].after,start,end,head,ts,msg),
        partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        0<*old(live),*old(live)+old(free)@.len()<=cap,
        cursor<*old(extent)<=shards,cap<=shards as int*7,shards<=old(regions)@.len()*8,
        routes::covers(used,*old(extent)),used.contains(id),
    ensures out==old(job).unwrap(),*final(job)==Some(replacement),
        final(free)@==old(free)@,*final(live)==*old(live),*final(extent)==*old(extent),
        final(regions)@==old(regions)@,
        source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        !l.f.frames[l.take].post[l.id as int].selected,
{
    let ghost f=l.f;
    let ghost j=l.take;
    let ghost t=f.frames[l.put].pre[l.id as int];
    let owned=take_job(job,false).unwrap();
    let mut waiting=retire_partition(cap,*extent,live,free,regions,id,previous,Ghost(used),
        Ghost(l.seat),Ghost(t),Ghost(l.close),Ghost(false));
    proof {
        assert(waiting && !free@.contains(id));
        delayed_snapshot(l,id,free@,cap);
    }
    let (slot,released)=owner_scan(*extent,cap,id,false,waiting,cursor,id,regions,head,take,
        &mut waiting,free,Ghost(used),Ghost(f),Ghost(l.put),Ghost(j),Ghost(l.id),
        Ghost(start),Ghost(end),Ghost(ts),Ghost(msg));
    proof {
        assert(slot==id && released && !waiting);
        assert(free@.last()==id);
        assert(free@.drop_last() =~= old(free)@);
    }
    let (next,_,_)=grow_partition(cap,shards,extent,live,free,regions,Ghost(used.remove(id))).unwrap();
    assert(next==id);
    proof {
        assert(used.remove(id).insert(id) =~= used);
        unique_regions(used,cap,free@,regions@,old(regions)@);
    }
    *job=Some(replacement);
    owned
}
}
