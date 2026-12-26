// Budgeted single-item recovery: no fairness assumption is needed
// for the caller to get the original item or a resumable pending state.
include!("inline_repair.rs");
verus! {
fn bounded<T>(value:T,local:bool,mut limit:usize)->(out:Result<T,Pending<T>>)
    requires limit>0,
    ensures match out {
        Ok(x)=>x==value,
        Err(p)=>valid_pending(p,value) && (cost(&p.1@)==2 || cost(&p.1@)==4),
    },
{
    let mut pending=match queue_roundtrip(value,local) {
        Ok((x,_))=>return Ok(x),
        Err(p)=>p,
    };
    loop
        invariant limit>0,valid_pending(pending,value),
        decreases limit,
    {
        let next=repair(pending,Ghost(value));
        if limit==1 {return next;}
        pending=match next {
            Ok(x)=>return Ok(x),
            Err(p)=>p,
        };
        limit-=1;
    }
}
}
