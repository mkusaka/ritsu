// Disconnected observer. The input describes the frozen owner, with
// arbitrary initialized bytes. The kernel never writes the Vec header.
include!("padded.rs");
mod cache {
    include!("recycle.rs");
    verus! {
        pub fn return_buffer<W>(cache:&mut Vec<Vec<u8>>,dirty:Vec<u8>,q:&mut BTreeMap<u128,W>,
            free:&mut usize,Ghost(s):Ghost<nat>)->(grant:Option<(u128,W)>)
            requires old(cache).len()<usize::MAX,btree_map_wf(old(q)),
                old(cache)@.len()==*old(free)+s,
            ensures btree_map_wf(final(q)),
                granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant),
                final(cache)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int}),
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
            Ok(grant)=>cache::granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant)
                && final(storage)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int})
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

use window::Loan;
verus! {
// Freeze the complete pool loan, including the non-Copy pool handle.
// The allocation holds the modeled owner header, not another byte array.
fn freeze<T>(v:T)->(r:FlightRight<T>)
    requires size_of::<T>()>0,
    ensures holds(r,v),
{
    layout_for_type_is_valid::<T>();
    let (raw,Tracked(region),Tracked(free))=allocate(core::mem::size_of::<T>(),core::mem::align_of::<T>());
    let tracked mut mem=region.into_typed::<T>(raw.addr());
    let data=raw as *mut T;
    ptr_mut_write(data,Tracked(&mut mem),v);
    FlightRight{data,bytes:Tracked(mem),free:Tracked(free)}
}

fn dropped_read<T,W>(mut b:Loan<T>,image:&[u8],n:usize,pending:usize,id:u64,
    submitted:bool,events:Vec<(u64,i32)>,storage:&mut Vec<Vec<u8>>,
    q:&mut BTreeMap<u128,W>,free:&mut usize,Ghost(s):Ghost<nat>)
    ->(out:Result<(T,Option<(u128,W)>),FlightRight<Loan<T>>>)
    requires size_of::<Loan<T>>() > 0,image.len()<=b.size<=b.data.len(),
        id<u64::MAX,id%256<n<=256,old(storage).len()<usize::MAX,
        btree_map_wf(old(q)),old(storage)@.len()==*old(free)+s,
    ensures out.is_ok() <==> (id%256>=consumed_prefix_spec(n,pending) ||
            terminal(events@,id,pending,submitted)),
        match out {
            Err(r)=>{
                let dirty=r.bytes@.value();
                &&& holds(r,dirty) && dirty.owner==b.owner && dirty.size==b.size
                &&& dirty.data@==b.data@.subrange(0,b.data@.len()-b.size)
                    + (image@ + b.data@.subrange(b.data@.len()-b.size+image.len(),b.data@.len() as int))
                &&& final(storage)@==old(storage)@ && *final(free)==*old(free) && final(q)@==old(q)@
            },
            Ok((pool,grant))=>pool==b.owner
                && cache::granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant)
                && final(storage)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int})
                && final(storage)@.len()==old(storage)@.len()+1
                && final(storage)@.drop_last()==old(storage)@
                && final(storage)@.last().len()==b.data.len()
                && forall|j:int|0<=j<b.data.len() ==> #[trigger] final(storage)@.last()@[j]==0,
        },
{
    let cut=consumed_prefix(n,pending);
    let index=data_index(id);
    // Model only the possible effect, never invent a completion count.
    if index<cut {
        window::read_prefix(&mut b.data,b.size,image);
    }
    let ghost value=b;
    let mut slot=Some(freeze(b));
    let released=match withdraw(&mut slot,index,cut) {
        Some(tail)=>tail,
        None=>match drain_history(slot.unwrap(),n,pending,id,submitted,events) {
            Ok(right)=>right,
            Err(live)=>return Err(live),
        },
    };
    let back=release_payload(released,Ghost(value));
    let grant=cache::return_buffer(storage,back.data,q,free,Ghost(s));
    Ok((back.owner,grant))
}
}
