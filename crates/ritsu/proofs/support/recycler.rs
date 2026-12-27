// Inserted by scripts/vacancy-proof.py. S and J preserve separately
// the signal and join identities. A true flag means Waiting(None).
use vstd::prelude::*;

verus! {
struct Parts<S,J> {
    signal:S,
    join:(J,bool),
}

type Spare<S,J> = (S,(J,bool));

spec fn after_retry<S,J>(available:Seq<Spare<S,J>>,old_pair:Option<Spare<S,J>>,unique:bool)
        ->Seq<Spare<S,J>> {
    if unique && old_pair.is_some() { available.push(old_pair.unwrap()) } else { available }
}

spec fn bounded<S,J>(available:Seq<Spare<S,J>>,deferred:Option<Spare<S,J>>)->bool {
    &&& available.len()<=256
    &&& deferred.is_some() ==> available.len()<256 && deferred.unwrap().1.1
    &&& forall|i:int| 0<=i<available.len() ==> (#[trigger] available[i]).1.1
}

#[verifier::spinoff_prover]
fn release<S,J>(cache:&mut Vec<Spare<S,J>>,deferred:&mut Option<Spare<S,J>>,
        mut parts:Parts<S,J>,width:usize,join_unique:bool,prior_unique:bool,current_unique:bool)
    requires bounded(old(cache)@,*old(deferred)),!parts.join.1,
    ensures bounded(final(cache)@,*final(deferred)),
        if width>256 || old(cache)@.len()>=256 || !join_unique {
            final(cache)@==old(cache)@ && *final(deferred)==*old(deferred)
        } else {
            let retry=after_retry(old(cache)@,*old(deferred),prior_unique);
            let fresh=(parts.signal,(parts.join.0,true));
            &&& final(cache)@==if retry.len()<256 && current_unique {retry.push(fresh)} else {retry}
            &&& *final(deferred)==if retry.len()<256 && !current_unique {Some(fresh)} else {None}
        },
{
    // RETURN_BRANCH
}
}

verus! {
struct Signal<S> {
    identity:S,
    id:usize,
    queued:bool,
}

#[verifier::spinoff_prover]
fn acquire<S,J>(cache:&mut Vec<Spare<Signal<S>,J>>,deferred:&Option<Spare<Signal<S>,J>>,
        id:usize,exclusive:bool,compatible:bool,new_signal:S,new_join:J)->(out:Parts<Signal<S>,J>)
    requires bounded(old(cache)@,*deferred),
    ensures bounded(final(cache)@,*deferred),
        out.signal.id==id,out.signal.queued,out.join.1,
        final(cache)@==if old(cache)@.len()==0 {old(cache)@} else {old(cache)@.drop_last()},
        if old(cache)@.len()>0 && exclusive {
            let candidate=old(cache)@.last();
            &&& out.signal.identity==candidate.0.identity
            &&& out.join.0==if compatible {candidate.1.0} else {new_join}
        } else {
            out.signal.identity==new_signal && out.join.0==new_join
        },
{
    // ACQUIRE_BRANCH
}
}
