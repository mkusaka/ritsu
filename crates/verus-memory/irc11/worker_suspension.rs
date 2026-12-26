// Repeated returns from user polling can preserve one address and
// credit for arbitrarily many dispatches. This checks the dispatched
// poll boundaries only. No fairness assumption forces a later wake.
include!("worker_replacement.rs");

verus! {
fn suspended<F>(job:Payload<F>,credit:&mut Option<usize>,worker:&mut Option<Option<u8>>,
        byte:u8,parents:&Vec<Option<usize>>)->(out:Payload<F>)
    requires job.live(),old(credit).is_some(),old(worker).is_some(),
    ensures out==job,out.live(),*final(credit)==*old(credit),
        *final(worker)==if parents.len()==0 {*old(worker)} else {Some(Some(byte))},
{
    let Payload{body,mut perm}=job;
    let mut n=0usize;
    while n<parents.len()
        invariant
            n<=parents.len(),perm@==job.perm@,body==job.body,job.live(),
            *credit==*old(credit),credit.is_some(),worker.is_some(),
            *worker==if n==0 {*old(worker)} else {Some(Some(byte))},
        decreases parents.len()-n,
    {
        perm=reply::pending_registered(body,perm,credit,worker,byte,parents[n]);
        n+=1;
    }
    Payload{body,perm}
}
}
