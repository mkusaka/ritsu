// The SC queue client supplies the eligible head under the same lock.
// Keep the wake with the queue when the flight is still live.
include!("file_pool.rs");
include!("../../ritsu/src/permit_steps.rs");
macro_rules! check_credit {
    (fn release_credit($n:ident:usize,$w:ident:bool)->(usize,bool) $body:block) => {
        verus! {
            fn release_credit($n:usize,$w:bool)->(out:(usize,bool))
                requires $n<usize::MAX,
                ensures out.1==$w,out.0==if $w {$n as int} else {$n+1},
            $body
        }
    };
}
permit_steps!(check_credit);

verus! {
fn return_credit<T,W>(a:&PAtomicWeakU8,owner:FlightRight<(Vec<u8>,T)>,
    Ghost(value):Ghost<(Vec<u8>,T)>,n:usize,pending:usize,epoch:u64,index:usize,
    queued:bool,scans:Vec<Pass>,storage:&mut Vec<Vec<u8>>,free:&mut usize,
    first:&mut Option<(u128,W)>,Ghost(assigned):Ghost<nat>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>)->(out:Result<(T,Option<(u128,W)>),FlightRight<(Vec<u8>,T)>>)
    requires size_of::<(Vec<u8>,T)>()>0,holds(owner,value),
        a.loc()==old(p).loc(),installed(*old(p),old(v)@,base,1u8),
        epoch<u64::MAX/256,index<n<=256,index<consumed_prefix_spec(n,pending),
        old(storage).len()<usize::MAX,old(storage)@.len()==*old(free)+assigned,
    ensures match out {
        Err(r)=>r==owner && holds(r,value) && final(storage)@==old(storage)@
            && *final(free)==*old(free) && *final(first)==*old(first),
        Ok((permit,wake))=>{
            &&& permit==value.1 && frontier(*final(p),base,base+2,4u8)
            &&& delivered(scans@,(epoch*256+index) as u64,pending,queued)
            &&& wake==*old(first) && final(first).is_none()
            &&& *final(free)+(if wake.is_some(){1int}else{0int})==*old(free)+1
            &&& final(storage)@.len()==*final(free)+assigned+(if wake.is_some(){1int}else{0int})
            &&& final(storage)@.drop_last()==old(storage)@
            &&& final(storage)@.last().len()==value.0.len()
            &&& forall|j:int|0<=j<value.0.len() ==> #[trigger] final(storage)@.last()@[j]==0
        },
    },
{
    let permit=match disconnected_pool(a,owner,Ghost(value),n,pending,epoch,index,
        queued,scans,storage,*free,Ghost(assigned),Tracked(p),Tracked(v),Ghost(base)) {
        Ok(permit)=>permit,
        Err(r)=>return Err(r),
    };
    let (available,handoff)=release_credit(*free,first.is_some() && !cfg!(steal_credit_control));
    *free=available;
    let wake=if handoff {first.take()} else {None};
    assert(wake==*old(first));
    Ok((permit,wake))
}
}
