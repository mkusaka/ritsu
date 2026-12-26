// Restore a global slot from a winning packed pop. The owner drains a
// quarantined byte into its free vector exactly once.
include!("worker_dequeue.rs");
mod routes {
    include!("../../ritsu/proofs/ticket_route.rs");
}
macro_rules! recover {
    ($admit:item $finish:item
     fn discard_stale($id:ident:usize,$d:ident:&mut bool,$f:ident:&mut Vec<usize>)->bool $body:block) => {
        verus! {
            fn discard_stale($id:usize,$d:&mut bool,$f:&mut Vec<usize>)->(out:bool)
                ensures out==*old($d),!*final($d),
                    final($f)@==if out {old($f)@.push($id)} else {old($f)@},
            {
                if cfg!(lost_drain_control) { return false; }
                $body
            }
        }
    };
}
owner_steps!(recover);

verus! {
proof fn pop_state(f:Flow,j:int,id:u8)
    requires physical(f,j),selected_byte(f,j,id),
    ensures ({
        let pre=f.frames[j].pre[id as int];
        let post=f.frames[j].post[id as int];
        &&& post.generation==pre.generation
        &&& post.selected==!pre.draining
        &&& !post.draining && !post.owed && !rows(f.q[j].next).contains(id)
        &&& pre.draining ==> post.gate>=RETIRED && post.publisher.is_none()
        &&& !pre.draining ==> post.gate==QUEUED && post.publisher==pre.publisher
    }),
{
    derive(f,j);
    assert(frame(f,j));
    let c=f.q[j];
    prefix(f.q,f.ops,f.wakes,id,j);
    destructive(c,id);
    if j>0 {reveal(linked);derive(f,j-1);link(f.q[j-1],c);}
    pre_cut(f,j,id);
    let gap=f.frames[j].gaps[id as int];
    assert(cut(f.frames[j].pre[id as int],f.frames[j].post[id as int],id,f.ops[j]));
    assert(safe(f.frames[j].post[id as int],false));
}

spec fn mapped(f:Flow,j:int,shard:usize,capacity:usize,free:Seq<usize>,draining:bool)->bool {
    &&& physical(f,j) && f.ops[j] is Pop && free.no_duplicates()
    &&& forall|id:u8| #[trigger] selected_byte(f,j,id) ==> {
        let index=shard as int * 7 + id;
        &&& index<capacity && !free.contains(index as usize)
        &&& f.frames[j].pre[id as int].draining==draining
    }
}

fn recycle_worker(current:u64,cas:Result<u64,u64>,shard:usize,capacity:usize,
        draining:&mut bool,free:&mut Vec<usize>,Ghost(f):Ghost<Flow>,Ghost(j):Ghost<int>)
        ->(out:(usize,bool))
    requires mapped(f,j,shard,capacity,old(free)@,*old(draining)),
        current==f.q[j].previous,cas==Ok(current),
    ensures final(free)@.no_duplicates(),!*final(draining),out.0<capacity,
        final(free)@==if out.1 {old(free)@.push(out.0)} else {old(free)@},
        exists|id:u8| #[trigger] selected_byte(f,j,id) && out.0==shard as int*7+id
            && out.1==!f.frames[j].post[id as int].selected
            && !f.frames[j].post[id as int].draining && !f.frames[j].post[id as int].owed
            && !rows(f.q[j].next).contains(id),
{
    let byte=take_owner(current,cas,Ghost(f),Ghost(j)).unwrap();
    proof {pop_state(f,j,byte);}
    let slot=routes::restore(shard,byte);
    let released=discard_stale(slot,draining,free);
    proof {
        if released {
            let n=old(free)@.len();
            assert forall|a:int,b:int|0<=a<b<free@.len() implies free@[a]!=free@[b] by {
                if b==n {assert(old(free)@.contains(free@[a]));}
            }
        }
        assert(selected_byte(f,j,byte));
    }
    (slot,released)
}
}
