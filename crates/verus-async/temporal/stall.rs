// The projected batch ends at completion or entry to frozen recovery.
// Time must advance on repeated empty scans. No fairness of data CQEs.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/stall.rs");

verus! {
spec fn step()->ActionPred<nat> {
    |s:nat,t:nat| t<s || (s==0 && t==0)
}
spec fn scan()->ActionPred<nat> {
    |s:nat,t:nat| t<=s
}
spec fn bound(n:nat)->StatePred<nat> { |s:nat| s<=n }

proof fn batch_exit(model:TempPred<nat>,n:nat)
    requires model.entails(always(lift_action(scan()))),
        model.entails(weak_fairness(step())),
    ensures model.entails(lift_state(bound(n)).leads_to(lift_state(bound(0)))),
    decreases n,
{
    let lower=if n==0 {0nat} else {(n-1) as nat};
    let p=bound(n);
    assert forall|s:nat| #[trigger] p(s) implies enabled(step())(s) by {
        assert(step()(s,0));
    }
    wf1(model,scan(),step(),p,bound(lower));
    if n>0 {
        batch_exit(model,lower);
        leads_to_trans(model,lift_state(p),lift_state(bound(lower)),lift_state(bound(0)));
    }
}

spec fn rank(active:usize,limit:u64,left:u64)->nat {
    if active==0 || left==0 {0nat}
    else {((active-1)*limit+left) as nat}
}

// A scan may retire several validated completions. Empty scans use
// cumulative elapsed samples. A same-tick interrupt may stutter.
fn project(before:usize,after:usize,limit:u64,a:u64,b:u64)->(out:u64)
    requires 0<before,after<=before,a<limit,a<=b,
    ensures
        scan()(rank(before,limit,(limit-a) as u64),rank(after,limit,out)),
        (after<before || a<b) ==> step()(rank(before,limit,(limit-a) as u64),rank(after,limit,out)),
        out==0 <==> (after==0 || (before==after && b>=limit)),
        0<after<before ==> out==limit,
{
    if after==0 {return 0;}
    if reset_after_progress(before,after) {
        assert((after-1)*limit+limit <= (before-1)*limit) by(nonlinear_arith)
            requires after<before, limit>0;
        return limit;
    }
    match stall_remaining(limit,b) {
        Some(v)=>v,
        None=>0,
    }
}
}

verus! {
// One CQ iteration after enter or EINTR. The driver moves to frozen
// recovery at the first invalid token, preserving the earlier debits.
// A successful iteration spends elapsed time unless a live slot moved.
fn active_turn<T>(slots:&mut [Option<Entry<T>>],tokens:&[u64],active:&mut usize,
    limit:u64,a:u64,b:u64)->(out:Result<u64,usize>)
    requires 0<*old(active)==remaining(old(slots)@,old(slots)@.len()),a<limit,a<=b,
    ensures *final(active)==remaining(final(slots)@,final(slots)@.len()),
        *final(active)==0 <==> forall|i:int|0<=i<final(slots).len() ==> (#[trigger] final(slots)@[i]).is_none(),
        match out {
            Err(i)=>i<tokens.len() && *final(active)+i==*old(active),
            Ok(left)=>{
                let r=rank(*old(active),limit,(limit-a) as u64);
                let t=rank(*final(active),limit,left);
                &&& *final(active)+tokens.len()==*old(active)
                &&& scan()(r,t)
                &&& (tokens.len()>0 || a<b) ==> step()(r,t)
                &&& left==0 <==> (*final(active)==0 || (tokens.len()==0 && b>=limit))
                &&& tokens.len()>0 && *final(active)>0 ==> left==limit
            },
        },
{
    let before=*active;
    let mut i=0usize;
    while i<tokens.len()
        invariant before==*old(active),i<=tokens.len(),*active+i==before,
            *active==remaining(slots@,slots@.len()),
        decreases tokens.len()-i,
    {
        let taken=active_cqe(slots,tokens[i],active);
        if taken.is_none() && !cfg!(count_invalid_control) {return Err(i);}
        i+=1;
    }
    proof {no_hidden(slots@,slots@.len());}
    Ok(project(before,*active,limit,a,b))
}
}
