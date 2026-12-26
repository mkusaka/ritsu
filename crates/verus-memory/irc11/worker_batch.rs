// A drain-only interval has no intervening admissions. Every distinct
// stale predecessor in the roster contributes exactly one free index,
// in packed FIFO order, before the target itself returns.
include!("worker_roster.rs");
verus! {
fn apply_drains(cap:usize,shards:usize,target:usize,extent:&mut usize,live:&mut usize,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,actions:&Vec<Activity>,Ghost(initial):Ghost<Set<usize>>,
        Ghost(ids):Ghost<Seq<usize>>,Ghost(l):Ghost<Late>)->(out:Ghost<Set<usize>>)
    requires delayed(l),target as int%7==l.id,
        protected(cap,shards,target,*old(extent),*old(live),old(free)@,old(regions)@,initial),
        populated(actions@,ids,initial),*old(live)+old(free)@.len()+ids.len()<cap,
        forall|k:int|0<=k<actions@.len() ==> witnessed(#[trigger] actions@[k],target as int/7,l),
    ensures protected(cap,shards,target,*final(extent),*final(live),final(free)@,final(regions)@,out@),
        *final(extent)==*old(extent),*final(live)==*old(live),final(free)@==old(free)@+ids,
{
    let mut i=0usize;
    let mut used=Ghost(initial);
    while i<actions.len()
        invariant i<=actions.len(),delayed(l),target as int%7==l.id,
            *old(extent)==*extent,*old(live)==*live,free@==old(free)@+ids.take(i as int),
            populated(actions@,ids,initial),*old(live)+old(free)@.len()+ids.len()<cap,
            forall|k:int|i<=k<ids.len() ==> used@.contains(#[trigger] ids[k]),
            forall|k:int|0<=k<actions@.len() ==> witnessed(#[trigger] actions@[k],target as int/7,l),
            protected(cap,shards,target,*extent,*live,free@,regions@,used@),
        decreases actions.len()-i,
    {
        let action=actions[i];
        let ghost before=used@;
        proof {
            release_exclusion(l,target,action);
            assert(action==Activity::Drain(ids[i as int]));
        }
        used=activity(cap,shards,target,extent,live,free,regions,action,used);
        proof {
            assert(used@==before.remove(ids[i as int]));
            assert forall|k:int|i<k<ids.len() implies used@.contains(#[trigger] ids[k]) by {
                assert(ids[k]!=ids[i as int]);
            }
            assert(free@ =~= old(free)@+ids.take(i as int+1));
        }
        i+=1;
    }
    assert(ids.take(i as int) =~= ids);
    used
}
}

verus! {
fn drain_word(cap:usize,shards:usize,id:usize,extent:&mut usize,live:&mut usize,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,entries:&Vec<Option<OwnerReply>>,
        cursor:usize,last:usize,previous:u8,head:u64,take:Result<u64,u64>,
        Ghost(used):Ghost<Set<usize>>,Ghost(jobs):Ghost<Set<usize>>,Ghost(l):Ghost<Late>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,
        Ghost(ts):Ghost<nat>,Ghost(msg):Ghost<ThreadView>)->(out:(Ghost<Set<usize>>,Ghost<Seq<usize>>))
    requires delayed(l),id as int%7==l.id,previous==l.close.previous,
        entries@.len()==l.take-l.put-1,
        forall|i:int|0<=i<entries@.len() ==> replayable(l.f,l.put+1+i,(id as int/7) as usize,#[trigger] entries@[i]),
        stable_jobs(l),roster_view(l,(id as int/7) as usize,used,jobs),
        head==l.f.q[l.take].previous,take==Ok(head),
        start.contains(l.f.q[l.put].end),load_acquire(l.f.q[l.take-1].after,start,end,head,ts,msg),
        partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        *old(live)==jobs.len(),jobs.contains(id),
        cursor<*old(extent)<=shards,cap<=shards as int*7,shards<=old(regions)@.len()*8,
        routes::covers(used,*old(extent)),used.contains(id),
    ensures final(free)@==(old(free)@+out.1@).push(id),final(free)@.no_duplicates(),
        out.1@.len()<=6,populated(moves(l.f,(id as int/7) as usize,l.put+1,l.take),out.1@,used),
        *final(live)+1==*old(live),*final(extent)==*old(extent),
        jobs.remove(id).subset_of(out.0@),jobs.remove(id).len()==*final(live),
        forall|x:usize| #[trigger] jobs.contains(x) ==> out.0@.contains(x)==(x!=id),
        partition(out.0@,cap,final(free)@,final(regions)@),routes::covers(out.0@,*final(extent)),
        !out.0@.contains(id),source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        !l.f.frames[l.take].post[l.id as int].selected,
        forall|i:int,j:int|0<=i<j<=l.take && #[trigger] stamps(l.f,l.take)[i].is_some()
            ==> stamps(l.f,l.take)[i]!=#[trigger] stamps(l.f,l.take)[j],
{
    let ghost f=l.f;
    let ghost j=l.take;
    let ghost t=f.frames[l.put].pre[l.id as int];
    proof {
        whole_ledger(l,(id as int/7) as usize,used,jobs);
        vstd::set_lib::lemma_len_subset(jobs,used);
        assert(jobs.len()>0);
    }
    let mut waiting=retire_partition(cap,*extent,live,free,regions,id,previous,Ghost(used),
        Ghost(l.seat),Ghost(t),Ghost(l.close),Ghost(false));
    let (shard,_)=routes::locate(id);
    let actions=ordered_moves(shard,entries,Ghost(l));
    let ghost ids:Seq<usize>;
    proof {
        ids=released_prefix(l,l.take-1,shard,used);
        debt_count(l,shard,used,jobs,ids);
    }
    let Ghost(active)=apply_drains(cap,shards,id,extent,live,free,regions,&actions,Ghost(used),
        Ghost(ids),Ghost(l));
    proof {delayed_snapshot(l,id,free@,cap);}
    let occupied=last<cap && !free_member(free,last);
    let (slot,released)=owner_scan(*extent,cap,last,occupied,false,cursor,id,regions,head,take,
        &mut waiting,free,Ghost(active),Ghost(f),Ghost(l.put),Ghost(j),Ghost(l.id),
        Ghost(start),Ghost(end),Ghost(ts),Ghost(msg));
    assert(slot==id && released && !waiting);
    proof {
        remaining_jobs(cap,used,jobs,old(free)@,old(regions)@,ids,id,active.remove(id),regions@);
    }
    (Ghost(active.remove(id)),Ghost(ids))
}
}
