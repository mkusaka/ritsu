// Elapsed samples share a monotonic origin until a valid CQE arrives.
include!("drain_batch.rs");
include!("../src/stall_steps.rs");
macro_rules! timed {
    (fn stall_remaining($n:ident:u64,$e:ident:u64)->Option<u64> $body:block) => {
        verus! {
            fn stall_remaining($n:u64,$e:u64)->(out:Option<u64>)
                ensures out.is_none() <==> $e>=$n,
                    out.is_some() ==> 0<out.unwrap() && out.unwrap()+$e==$n,
            $body
        }
    };
    (fn reset_after_progress($b:ident:usize,$a:ident:usize)->bool $body:block) => {
        verus! {
            fn reset_after_progress($b:usize,$a:usize)->(out:bool)
                ensures out <==> 0<$a<$b,
            $body
        }
    };
}
stall_steps!(timed);
stall_reset!(timed);
verus! {
// An interrupt may already have submitted a prefix. Expiration does
// not grant a right to remove a consumed flight, even after repeated
// empty CQ scans. Only an unentered tail can be withdrawn here.
fn expire<T>(value:T,count:usize,pending:usize,i:usize,limit:u64,a:u64,b:u64)
    ->(out:(Option<T>,Option<T>))
    requires i<count,a<=b,limit<=b,
    ensures if i<consumed_prefix_spec(count,pending) {
        out==(Some(value),None::<T>)
    }else{out==(None::<T>,Some(value))},
{
    let mut flight=Some(value);
    let first=stall_remaining(limit,a);
    let progress=reset_after_progress(count,count);
    assert(!progress);
    let final_wait=stall_remaining(limit,b);
    assert(final_wait.is_none());
    let cut=consumed_prefix(count,pending);
    let returned=withdraw(&mut flight,i,cut);
    (flight,returned)
}

fn interrupted(limit:u64,a:u64,b:u64,active:usize)->(out:Option<u64>)
    requires a<b,a<limit,active>0,
    ensures out.is_some() ==> 0<out.unwrap()<limit-a,
        out.is_none() <==> b>=limit,
{
    let left=stall_remaining(limit,a).unwrap();
    let next=if reset_after_progress(active,active) {Some(limit)} else {stall_remaining(limit,b)};
    assert(next.is_some() ==> next.unwrap()<left);
    next
}
}
