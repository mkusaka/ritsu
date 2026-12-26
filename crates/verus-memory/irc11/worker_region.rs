// Project the same winning pop onto the owner counter read by the
// sparse cursor. A stale pop returns its index and removes one member.
include!("worker_recycle.rs");
include!("../../ritsu/src/region_steps.rs");
macro_rules! recover_region {
    ($claim:item fn release_region($r:ident:&mut usize) $release:block $skip:item) => {
        verus! {
            fn release_region($r:&mut usize)
                requires *old($r)>0,
                ensures *final($r)+1==*old($r),
            $release
        }
    };
}
region_steps!(recover_region);

verus! {
// For this block, members are the complement of physical free slots.
// The predicate includes an arbitrary partial block at the tail.
spec fn member(slot:usize,shard:usize,cap:usize,free:Seq<usize>)->bool {
    slot<cap && slot as int/56==shard as int/8 && !free.contains(slot)
}
spec fn roster(set:Set<usize>,shard:usize,cap:usize,free:Seq<usize>)->bool {
    forall|slot:usize| #[trigger] set.contains(slot)==member(slot,shard,cap,free)
}

proof fn returned(set:Set<usize>,shard:usize,cap:usize,free:Seq<usize>,id:usize)
    requires roster(set,shard,cap,free),set.contains(id),
    ensures roster(set.remove(id),shard,cap,free.push(id)),
{
    assert forall|slot:usize| #[trigger] set.remove(id).contains(slot)==
            member(slot,shard,cap,free.push(id)) by {
        let ext=free.push(id);
        if ext.contains(slot) {
            let k=ext.index_of(slot);
            if k<free.len() {assert(free[k]==slot);}
        }
        if free.contains(slot) {assert(ext[free.index_of(slot)]==slot);}
        if slot==id {assert(ext[free.len() as int]==slot);}
    }
}

fn on_dequeue(count:&mut usize,released:bool)
    requires *old(count)>0,
    ensures *final(count)+if released {1int} else {0int}==*old(count),
{
    if released && !cfg!(lost_region_control) {release_region(count);}
}

fn observe_recycle(current:u64,cas:Result<u64,u64>,shard:usize,capacity:usize,
        draining:&mut bool,free:&mut Vec<usize>,count:&mut usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(f):Ghost<Flow>,Ghost(j):Ghost<int>)
        ->(out:(usize,bool))
    requires mapped(f,j,shard,capacity,old(free)@,*old(draining)),
        current==f.q[j].previous,cas==Ok(current),
        roster(set,shard,capacity,old(free)@),set.len()==*old(count),
    ensures final(free)@.no_duplicates(),!*final(draining),out.0<capacity,
        *final(count)==0 ==> out.1,
        ({
            let after=if out.1 {set.remove(out.0)} else {set};
            &&& after.len()==*final(count) && roster(after,shard,capacity,final(free)@)
            &&& after.contains(out.0)==!out.1
            &&& forall|slot:usize| #[trigger] set.contains(slot) && slot!=out.0 ==> after.contains(slot)
        }),
{
    let result=recycle_worker(current,cas,shard,capacity,draining,free,Ghost(f),Ghost(j));
    proof {
        let id=choose|id:u8| #[trigger] selected_byte(f,j,id) && result.0==shard as int*7+id
            && result.1==!f.frames[j].post[id as int].selected
            && !f.frames[j].post[id as int].draining && !f.frames[j].post[id as int].owed
            && !rows(f.q[j].next).contains(id);
        assert(selected_byte(f,j,id));
        assert(result.0 as int/56==shard as int/8);
        assert(set.contains(result.0));
        if result.1 {returned(set,shard,capacity,old(free)@,result.0);}
    }
    on_dequeue(count,result.1);
    result
}
}
