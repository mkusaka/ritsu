use std::collections::VecDeque;
use vstd::prelude::*;
mod steps { include!("../src/blocking/elastic_steps.rs"); }
use steps::*;

verus! {
fn admit<J,P>(q:&mut VecDeque<(J,P)>,entry:(J,P),idle:usize,threads:usize,
    limit:usize,refused:bool)->(out:(usize,usize,Option<(J,P)>))
    requires limit>0,idle<=threads,old(q)@.len()>0 ==> threads>0,
    ensures out.1<=out.0,out.0==threads || (out.0==threads+1 && out.0<=limit),
        out.2.is_some()==(refused && threads==0),
        if out.2.is_some() {out.2==Some(entry) && final(q)@==old(q)@}
        else {out.0>0 && final(q)@==old(q)@.push(entry)},
{
    let mut counts=(threads,idle);
    if needs_worker(q.len(),idle,threads,limit) {
        if refused {
            if threads==0 {return (threads,idle,Some(entry));}
        } else {counts=started_counts(threads,idle);}
    }
    offer_job(q,entry);
    (counts.0,counts.1,None)
}

// A timeout is only an observation made by the Condvar. Queue state
// at reacquisition determines whether the worker can actually exit.
fn after_wait<J>(q:&VecDeque<J>,expired:bool,threads:usize,idle:usize)
    ->(out:(usize,usize))
    requires 0<idle<=threads,
    ensures out.1<=out.0,q@.len()>0 ==> out==(threads,idle) && out.0>0,
        out.0==0 ==> q@.len()==0,
        (out.0<threads)==(expired && q@.len()==0),
{
    if timeout_exit(expired,q.len()==0) {
        retired_counts(threads,idle)
    } else {(threads,idle)}
}
}
verus! {
// A lower limit can retire an excess worker only after it observes an
// empty FIFO. A claimed job carries the semaphore permit out of the lock.
pub(crate) fn serve<J,P>(q:&mut VecDeque<(J,P)>,threads:usize,idle:usize,limit:usize)
    ->(out:(usize,usize,Option<(J,P)>))
    requires 0<idle<=threads,limit>0,
    ensures out.1<=out.0,
        if old(q)@.len()>0 {
            out.0==threads && out.1+1==idle && out.2==Some(old(q)@[0])
            && final(q)@==old(q)@.drop_first()
        } else {
            out.2.is_none() && final(q)@==old(q)@
            && if threads>limit {out.0+1==threads && out.1+1==idle}
                else {out.0==threads && out.1==idle}
        },
{
    if let Some(entry)=take_job(q) {
        (threads,idle-1,Some(entry))
    } else if threads>limit {
        let counts=retired_counts(threads,idle);
        (counts.0,counts.1,None)
    } else {(threads,idle,None)}
}
}
fn main() {}
