include!("readiness.rs");
mod quota { include!("../../verus-async/proofs/budget.rs"); }
verus! {
// Before the next syscall, an unregistered task has one more free
// retry (the mandatory recheck) than an enrolled task. EINTR keeps
// the listener. Even a ready listener spends a unit on settlement.
spec fn credit(left:u32,enrolled:bool)->nat {
    2nat*(left as nat) + if enrolled {0nat} else {1nat}
}
fn retry<T>(listener:&mut Option<T>,fresh:T,interrupted:bool,left:u32)
    ->(out:(u32,bool))
    ensures
        !out.1 ==> credit(out.0,final(listener).is_some()) < credit(left,old(listener).is_some()),
        out.1 ==> left==0,
        !interrupted && old(listener).is_none() ==> *final(listener)==Some(fresh) && !out.1,
        interrupted ==> *final(listener)==*old(listener),
{
    if interrupted {
        let _=retry_interrupted::<()>(None);
        return quota::charge(left);
    }
    match retry_interest::<T,()>(listener,None).unwrap() {
        Some(_)=>quota::charge(left),
        None=>{
            *listener=Some(fresh);
            (left,false)
        },
    }
}
}
