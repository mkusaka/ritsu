// Disconnected observer. The input describes the frozen owner, with
// arbitrary initialized bytes. The kernel never writes the Vec header.
include!("uring.rs");
mod cache {
    include!("recycle.rs");
    verus! {
        pub fn return_buffer<W>(cache:&mut Vec<Vec<u8>>,dirty:Vec<u8>,q:&mut BTreeMap<u128,W>,
            free:&mut usize,Ghost(s):Ghost<nat>)->(grant:Option<(u128,W)>)
            requires old(cache).len()<usize::MAX,btree_map_wf(old(q)),
                old(cache)@.len()==*old(free)+s,
            ensures final(cache)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int}),
                final(cache)@.len()==old(cache)@.len()+1,final(cache)@.drop_last()==old(cache)@,
                final(cache)@.last().len()==dirty.len(),
                forall|j:int|0<=j<dirty.len() ==> #[trigger] final(cache)@.last()@[j]==0,
        {
            return_locked(cache,dirty,q,free,Ghost(s))
        }
    }
}
use std::collections::BTreeMap;
use vstd::std_specs::btree::btree_map_wf;
verus! {
fn pooled_loss<W>(owner:FlightRight<Vec<u8>>,Ghost(dirty):Ghost<Vec<u8>>,
    n:usize,pending:usize,id:u64,submitted:bool,events:Vec<(u64,i32)>,
    storage:&mut Vec<Vec<u8>>,q:&mut BTreeMap<u128,W>,free:&mut usize,Ghost(s):Ghost<nat>)
    ->(out:Result<Option<(u128,W)>,FlightRight<Vec<u8>>>)
    requires holds(owner,dirty),size_of::<Vec<u8>>() > 0,
        id<u64::MAX,id%256<n<=256,old(storage).len()<usize::MAX,
        btree_map_wf(old(q)),old(storage)@.len()==*old(free)+s,
    ensures out.is_ok() <==> (id%256>=consumed_prefix_spec(n,pending) ||
            terminal(events@,id,pending,submitted)),
        match out {
            Err(retained)=>holds(retained,dirty) && final(storage)@==old(storage)@
                && *final(free)==*old(free) && final(q)@==old(q)@,
            Ok(grant)=>final(storage)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int})
                && final(storage)@.len()==old(storage)@.len()+1
                && final(storage)@.drop_last()==old(storage)@
                && final(storage)@.last().len()==dirty.len()
                && forall|j:int|0<=j<dirty.len() ==> #[trigger] final(storage)@.last()@[j]==0,
        },
{
    let mut slot=Some(owner);
    let cut=consumed_prefix(n,pending);
    let released=match withdraw(&mut slot,(id%256) as usize,cut) {
        Some(tail)=>tail,
        None=>match drain_history(slot.unwrap(),n,pending,id,submitted,events) {
            Ok(right)=>right,
            Err(retained)=>return Err(retained),
        },
    };
    let buffer=release_payload(released,Ghost(dirty));
    Ok(cache::return_buffer(storage,buffer,q,free,Ghost(s)))
}
}
