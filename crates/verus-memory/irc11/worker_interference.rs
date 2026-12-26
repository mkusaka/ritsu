// Overapproximate owner activity on other physical seats while one
// stale publication is outstanding. Ignore the order of foreign calls
// to user futures. Reuse the shared stack, region and extent decisions.
include!("worker_drain_scan.rs");
include!("worker_footprint.rs");
include!("worker_owed.rs");

verus! {
#[derive(Copy,Clone)]
enum Activity { Admit, Retire(usize,bool), Drain(usize) }

fn free_member(free:&Vec<usize>,id:usize)->(found:bool)
    ensures found==free@.contains(id),
{
    let mut i=0usize;
    while i<free.len()
        invariant i<=free@.len(),forall|j:int|0<=j<i ==> #[trigger] free@[j]!=id,
        decreases free.len()-i,
    {
        if free[i]==id {return true;}
        i+=1;
    }
    proof {if free@.contains(id) {assert(free@[free@.index_of(id)]==id);}}
    false
}

spec fn protected(cap:usize,shards:usize,target:usize,extent:usize,live:usize,
        free:Seq<usize>,regions:Seq<usize>,used:Set<usize>)->bool {
    &&& partition(used,cap,free,regions) && free.no_duplicates()
    &&& routes::covers(used,extent) && used.contains(target)
    &&& live+free.len()<cap && cap<=shards as int*7 && extent<=shards
    &&& shards<=regions.len()*8
}

fn activity(cap:usize,shards:usize,target:usize,extent:&mut usize,live:&mut usize,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,action:Activity,Ghost(used):Ghost<Set<usize>>)
        ->(out:Ghost<Set<usize>>)
    requires protected(cap,shards,target,*old(extent),*old(live),old(free)@,old(regions)@,used),
        cfg!(drain_protected_control) || foreign(action,target),
    ensures protected(cap,shards,target,*final(extent),*final(live),final(free)@,final(regions)@,out@),
        *old(extent)<=*final(extent),
        match action {
            Activity::Drain(id)=>used.contains(id) && *old(live)+old(free)@.len()+1<cap ==>
                *final(live)==*old(live) && *final(extent)==*old(extent)
                && final(free)@==old(free)@.push(id) && out@==used.remove(id),
            _=>true,
        },
{
    let id=match action {
        Activity::Admit=>{
            let next=grow_partition(cap,shards,extent,live,free,regions,Ghost(used));
            if let Some((fresh,_,_))=next {
                assert(fresh!=target);
                return Ghost(used.insert(fresh));
            }
            return Ghost(used);
        },
        Activity::Retire(id,_)=>id,
        Activity::Drain(id)=>id,
    };
    if id>=cap || free_member(free,id) {return Ghost(used);}
    assert(used.contains(id));
    match action {
        Activity::Retire(_,debt)=>{
            if *live==0 {return Ghost(used);}
            finish_slot(id,debt,live,free);
            if debt {return Ghost(used);}
        },
        Activity::Drain(_)=>{
            if *live+free.len()+1>=cap {return Ghost(used);}
            let mut stale=true;
            let released=discard_stale(id,&mut stale,free);
            assert(released);
        },
        _=>{assert(false);},
    }
    proof {
        let n=old(free)@.len();
        assert forall|i:int,j:int|0<=i<j<free@.len() implies free@[i]!=free@[j] by {
            if j==n {assert(old(free)@.contains(free@[i]));}
        }
        released_partition(used,cap,old(free)@,old(regions)@,id);
    }
    let k=routes::slot_region(id);
    let mut count=regions[k];
    release_region(&mut count);
    regions.set(k,count);
    assert(used.remove(id).contains(target));
    Ghost(used.remove(id))
}

fn replay_activity(cap:usize,shards:usize,target:usize,extent:&mut usize,live:&mut usize,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,actions:&Vec<Activity>,Ghost(initial):Ghost<Set<usize>>)
        ->(out:Ghost<Set<usize>>)
    requires protected(cap,shards,target,*old(extent),*old(live),old(free)@,old(regions)@,initial),
        forall|k:int|0<=k<actions@.len() ==> foreign(#[trigger] actions@[k],target),
    ensures protected(cap,shards,target,*final(extent),*final(live),final(free)@,final(regions)@,out@),
        *old(extent)<=*final(extent),
{
    let mut i=0usize;
    let mut used=Ghost(initial);
    while i<actions.len()
        invariant i<=actions.len(),*old(extent)<=*extent,
            forall|k:int|0<=k<actions@.len() ==> foreign(#[trigger] actions@[k],target),
            protected(cap,shards,target,*extent,*live,free@,regions@,used@),
        decreases actions.len()-i,
    {
        used=activity(cap,shards,target,extent,live,free,regions,actions[i],used);
        i+=1;
    }
    used
}
}

verus! {
// Foreign activity changes the free stack and may extend the scan.
// Every valid final cursor and hint is represented. The synchronized
// winning probe still releases exactly this generation, without polling.
fn delayed_activity(cap:usize,shards:usize,id:usize,extent:&mut usize,live:&mut usize,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,actions:&Vec<Activity>,
        cursor:usize,last:usize,previous:u8,head:u64,take:Result<u64,u64>,
        Ghost(used):Ghost<Set<usize>>,Ghost(l):Ghost<Late>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,
        Ghost(ts):Ghost<nat>,Ghost(msg):Ghost<ThreadView>)->(out:Ghost<Set<usize>>)
    requires delayed(l),id as int%7==l.id,previous==l.close.previous,
        forall|k:int|0<=k<actions@.len() ==> witnessed(#[trigger] actions@[k],id as int/7,l),
        head==l.f.q[l.take].previous,take==Ok(head),
        start.contains(l.f.q[l.put].end),load_acquire(l.f.q[l.take-1].after,start,end,head,ts,msg),
        partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        0<*old(live),*old(live)+old(free)@.len()<=cap,
        *old(extent)<=shards,cap<=shards as int*7,shards<=old(regions)@.len()*8,
        routes::covers(used,*old(extent)),used.contains(id),
    ensures final(free)@.len()>0,final(free)@.last()==id,final(free)@.no_duplicates(),
        *final(live)+final(free)@.len()<=cap,*old(extent)<=*final(extent)<=shards,
        partition(out@,cap,final(free)@,final(regions)@),routes::covers(out@,*final(extent)),
        !out@.contains(id),source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        !l.f.frames[l.take].post[l.id as int].selected,
{
    let ghost f=l.f;
    let ghost j=l.take;
    let ghost t=f.frames[l.put].pre[l.id as int];
    let mut waiting=retire_partition(cap,*extent,live,free,regions,id,previous,Ghost(used),
        Ghost(l.seat),Ghost(t),Ghost(l.close),Ghost(false));
    proof {
        assert forall|k:int|0<=k<actions@.len() implies foreign(#[trigger] actions@[k],id) by {
            release_exclusion(l,id,actions@[k]);
        }
    }
    let Ghost(active)=replay_activity(cap,shards,id,extent,live,free,regions,actions,Ghost(used));
    proof {delayed_snapshot(l,id,free@,cap);}
    let position=if cursor<*extent {cursor} else {0usize};
    let occupied=last<cap && !free_member(free,last);
    let (slot,released)=owner_scan(*extent,cap,last,occupied,false,position,id,regions,head,take,
        &mut waiting,free,Ghost(active),Ghost(f),Ghost(l.put),Ghost(j),Ghost(l.id),
        Ghost(start),Ghost(end),Ghost(ts),Ghost(msg));
    assert(slot==id && released && !waiting);
    Ghost(active.remove(id))
}
}
