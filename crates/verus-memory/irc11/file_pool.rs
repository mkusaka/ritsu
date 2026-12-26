include!("file_quarantine.rs");
mod cache {
    include!("../../ritsu/proofs/readiness.rs");
    include!("../../ritsu/proofs/support/cache_return.rs");
    verus! {
        pub fn put(storage:&mut Vec<Vec<u8>>,dirty:Vec<u8>,free:usize,Ghost(assigned):Ghost<nat>)
            requires old(storage).len()<usize::MAX,old(storage)@.len()==free+assigned,
            ensures final(storage)@.len()==free+assigned+1,
                final(storage)@.drop_last()==old(storage)@,
                final(storage)@.last().len()==dirty.len(),
                forall|j:int|0<=j<dirty.len() ==> #[trigger] final(storage)@.last()@[j]==0,
        {
            cache_return(storage,dirty,free,Ghost(assigned),Ghost(0),Ghost(0))
        }
    }
}

// This cut precedes permit publication. A concurrent waiter cannot
// observe the new credit while the allocation still belongs to the SQ.
verus! {
fn disconnected_pool<T>(a:&PAtomicWeakU8,owner:FlightRight<(Vec<u8>,T)>,
    Ghost(value):Ghost<(Vec<u8>,T)>,n:usize,pending:usize,epoch:u64,index:usize,
    queued:bool,scans:Vec<Pass>,storage:&mut Vec<Vec<u8>>,free:usize,Ghost(assigned):Ghost<nat>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>)->(out:Result<T,FlightRight<(Vec<u8>,T)>>)
    requires size_of::<(Vec<u8>,T)>()>0,holds(owner,value),
        a.loc()==old(p).loc(),installed(*old(p),old(v)@,base,1u8),
        epoch<u64::MAX/256,index<n<=256,index<consumed_prefix_spec(n,pending),
        old(storage).len()<usize::MAX,old(storage)@.len()==free+assigned,
    ensures match out {
        Err(held)=>held==owner && holds(held,value) && final(storage)@==old(storage)@,
        Ok(permit)=>permit==value.1 && frontier(*final(p),base,base+2,4u8)
            && delivered(scans@,(epoch*256+index) as u64,pending,queued)
            && final(storage)@.len()==free+assigned+1
            && final(storage)@.drop_last()==old(storage)@
            && final(storage)@.last().len()==value.0.len()
            && forall|j:int|0<=j<value.0.len() ==> #[trigger] final(storage)@.last()@[j]==0,
    },
{
    let (dirty,permit)=match disconnect(a,owner,Ghost(value),n,pending,epoch,index,queued,scans,
        Tracked(&mut *p),Tracked(v),Ghost(base)) {
        Err(held)=>if cfg!(pool_early_control) {release_payload(held,Ghost(value))} else {return Err(held);},
        Ok(data)=>data,
    };
    assert(delivered(scans@,(epoch*256+index) as u64,pending,queued));
    cache::put(storage,dirty,free,Ghost(assigned));
    Ok(permit)
}
}
