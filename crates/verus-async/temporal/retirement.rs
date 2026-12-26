// Count each removed slot as one service edge, even when the owner
// coalesces several removals into a single report.
include!("service.rs");
mod ring {include!("../../ritsu/proofs/uring.rs");}
include!("../../ritsu/proofs/retirement_wait.rs");

verus! {
spec fn phase(n:nat)->Wait {
    if n==0 {Wait::Selected} else {Wait::Queued((n-1) as nat)}
}

proof fn remove_slot<T>(v:Seq<Option<T>>,end:nat,i:int)
    requires end<=v.len(),0<=i<v.len(),v[i].is_some(),
    ensures remaining(v,end)==remaining(v.update(i,None),end)+if i<end {1nat}else{0nat},
    decreases end,
{
    if end>0 {
        remove_slot(v,(end-1) as nat,i);
        if i==end-1 {assert(v.update(i,None)[end-1].is_none());}
        else {assert(v.update(i,None)[end-1]==v[end-1]);}
    }
}

enum Cause { Tail, Data(u64,u64), Marker(bool,u64,i32) }

spec fn permits(c:Cause,i:usize,k:usize)->bool {
    match c {
        Cause::Tail=>i>=k,
        Cause::Data(expected,got)=>i<k && expected==got,
        Cause::Marker(armed,id,rc)=>i<k && armed && id==u64::MAX && rc==0,
    }
}

fn retire_one<T>(v:&mut [Option<T>],i:usize,k:usize,c:Cause)->(out:Option<T>)
    requires i<old(v)@.len(),
    ensures permits(c,i,k) ==> (out==old(v)@[i as int] && final(v)@==old(v)@.update(i as int,None)),
        !permits(c,i,k) ==> (out.is_none() && final(v)@==old(v)@),
        next()(phase(remaining(old(v)@,old(v)@.len())),phase(remaining(final(v)@,final(v)@.len()))),
        out.is_some() ==> handoff()(phase(remaining(old(v)@,old(v)@.len())),phase(remaining(final(v)@,final(v)@.len()))),
{
    let ghost before=v@;
    let item=match c {
        Cause::Tail=>ring::withdraw(&mut v[i],i,k),
        Cause::Data(expected,got)=>if i<k {ring::claim_completion(&mut v[i],expected,got)} else {None},
        Cause::Marker(armed,id,rc)=>if i<k {
            ring::after_drain(&mut v[i],ring::witnessed(armed,id,rc))
        } else {None},
    };
    if item.is_some() {
        proof {remove_slot(before,before.len(),i as int);}
    }else{
        assert(v@ =~= before);
    }
    item
}

// Weak service requires a terminal witness for some remaining slot,
// not a guarantee that Linux will produce it. Observation additionally
// requires terminal publication, callback delivery and fair repoll.
proof fn eventual_retirement<T>(model:TempPred<Wait>,v:Seq<Option<T>>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
        exists|i:int| 0<=i<v.len() && (#[trigger] v[i]).is_some(),
    ensures model.entails(lift_state(|w:Wait|w==phase(remaining(v,v.len()))).leads_to(lift_state(consumed()))),
{
    no_hidden(v,v.len());
    let r=(remaining(v,v.len())-1) as nat;
    assert((|w:Wait|w==phase(remaining(v,v.len()))) =~= queued(r));
    eventual_observation(model,r);
}
}
