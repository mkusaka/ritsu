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

verus! {
// Every skipped release leaves both the cache and the pending pair
// untouched. This permits arbitrary skips between the two returns.
#[verifier::spinoff_prover]
fn skip_ineligible<S,J>(cache:&mut Vec<Spare<S,J>>,deferred:&mut Option<Spare<S,J>>,
        batch:Vec<(Parts<S,J>,usize,bool)>)
    requires bounded(old(cache)@,*old(deferred)),
        forall|i:int| 0<=i<batch.len() ==> {
            !(#[trigger] batch@[i]).0.join.1 && (batch@[i].1>256 || !batch@[i].2)
        },
    ensures final(cache)@==old(cache)@,*final(deferred)==*old(deferred),
{
    let mut pending=batch;
    while pending.len()>0
        invariant cache@==old(cache)@,*deferred==*old(deferred),
            bounded(cache@,*deferred),pending.len()<=batch.len(),
            forall|i:int|0<=i<pending.len() ==> #[trigger] pending@[i]==batch@[i],
            forall|i:int|0<=i<batch.len() ==> {
                !(#[trigger] batch@[i]).0.join.1 && (batch@[i].1>256 || !batch@[i].2)
            },
        decreases pending.len(),
    {
        let (parts,width,unique)=pending.pop().unwrap();
        assert((parts,width,unique)==batch@[pending.len() as int]);
        release(cache,deferred,parts,width,unique,true,true);
    }
}

#[verifier::spinoff_prover]
fn last_place<S,J>(cache:&mut Vec<Spare<Signal<S>,J>>,earlier:Parts<Signal<S>,J>,later:Parts<Signal<S>,J>,
        skipped:Vec<(Parts<Signal<S>,J>,usize,bool)>,retained:bool,compatible:bool,exclusive:bool,
        fallback:S,empty:J,id:usize)->(out:Parts<Signal<S>,J>)
    requires old(cache)@.len()==255,bounded(old(cache)@,None),!earlier.join.1,!later.join.1,
        earlier.signal.identity!=later.signal.identity,earlier.signal.identity!=fallback,
        forall|i:int| 0<=i<skipped.len() ==> {
            !(#[trigger] skipped@[i]).0.join.1 && (skipped@[i].1>256 || !skipped@[i].2)
        },
    ensures final(cache)@==old(cache)@,out.signal.id==id,out.signal.queued,out.join.1,
        retained ==> out.signal.identity!=earlier.signal.identity,
        out.signal.identity==if !exclusive {fallback}
            else if retained {later.signal.identity} else {earlier.signal.identity},
        out.join.0==if !exclusive || !compatible {empty}
            else if retained {later.join.0} else {earlier.join.0},
{
    let mut deferred=None;
    release(cache,&mut deferred,earlier,256,true,false,false);
    assert(deferred==Some((earlier.signal,(earlier.join.0,true))));
    skip_ineligible(cache,&mut deferred,skipped);
    release(cache,&mut deferred,later,256,true,!retained,true);
    let ghost accepted=if retained {later} else {earlier};
    assert(cache@==old(cache)@.push((accepted.signal,(accepted.join.0,true))));
    assert(cache.len()==256 && deferred.is_none());
    let out=acquire(cache,&deferred,id,exclusive,compatible,fallback,empty);
    assert(cache@ =~= old(cache)@);
    out
}
}

verus! {
// The blocked identity may reside in deferred. An escaped alias
// prevents either exclusivity check from authorizing that identity.
spec fn excludes<S,J>(cache:Seq<Spare<Signal<S>,J>>,blocked:S)->bool {
    forall|i:int|0<=i<cache.len() ==> (#[trigger] cache[i]).0.identity!=blocked
}

#[verifier::spinoff_prover]
fn guarded_return<S,J>(cache:&mut Vec<Spare<Signal<S>,J>>,deferred:&mut Option<Spare<Signal<S>,J>>,
        item:Parts<Signal<S>,J>,width:usize,join_unique:bool,prior:bool,current:bool,Ghost(blocked):Ghost<S>)
    requires bounded(old(cache)@,*old(deferred)),excludes(old(cache)@,blocked),!item.join.1,
        current ==> item.signal.identity!=blocked,
        prior && old(deferred).is_some() ==> old(deferred).unwrap().0.identity!=blocked,
    ensures bounded(final(cache)@,*final(deferred)),excludes(final(cache)@,blocked),
{
    release(cache,deferred,item,width,join_unique,prior,current);
    proof {
        let base=old(cache)@;
        let retried=after_retry(base,*old(deferred),prior);
        assert forall|i:int| 0<=i<cache.len() implies
            (#[trigger] cache@[i]).0.identity!=blocked by {
            if i<base.len() {
                assert(cache@[i]==base[i]);
            } else if i<retried.len() {
                assert(prior && old(deferred).is_some());
                assert(cache@[i]==old(deferred).unwrap());
            } else {
                assert(current && cache@[i].0==item.signal);
            }
        }
    }
}

#[verifier::spinoff_prover]
fn guarded_acquire<S,J>(cache:&mut Vec<Spare<Signal<S>,J>>,deferred:&Option<Spare<Signal<S>,J>>,
        id:usize,exclusive:bool,compatible:bool,new_signal:S,new_join:J,Ghost(blocked):Ghost<S>)
        ->(out:Parts<Signal<S>,J>)
    requires bounded(old(cache)@,*deferred),excludes(old(cache)@,blocked),new_signal!=blocked,
    ensures bounded(final(cache)@,*deferred),excludes(final(cache)@,blocked),
        out.signal.identity!=blocked,out.signal.id==id,out.signal.queued,out.join.1,
{
    let out=acquire(cache,deferred,id,exclusive,compatible,new_signal,new_join);
    proof {
        assert forall|i:int| 0<=i<cache.len() implies
            (#[trigger] cache@[i]).0.identity!=blocked by {
            assert(cache@[i]==old(cache)@[i]);
        }
        if old(cache)@.len()>0 {
            let last=old(cache)@.len()-1;
            assert(old(cache)@[last].0.identity!=blocked);
        }
    }
    out
}
}

// RECEIPT_STEPS
use join::Slot;

verus! {
#[verifier::spinoff_prover]
fn consume_reply<S,J,R,W>(slot:&mut Slot<R,W>,handle:&mut Option<Parts<S,J>>,next:Option<W>,
        cache:&mut Vec<Spare<S,J>>,deferred:&mut Option<Spare<S,J>>,
        nested:bool,width:usize,exclusive:bool,prior:bool,current:bool,Ghost(value):Ghost<R>)
        ->(out:(Option<R>,Option<W>))
    requires bounded(old(cache)@,*old(deferred)),old(handle).is_some(),!old(handle).unwrap().join.1,
        *old(slot)==Slot::<R,W>::Finished(value),
    ensures final(handle).is_none(),*final(slot)==Slot::<R,W>::Taken,
        out==(Some(value),next),bounded(final(cache)@,*final(deferred)),
        nested ==> final(cache)@==old(cache)@ && *final(deferred)==*old(deferred),
{
    // CHECKED_OBSERVE
    match previous {
        Slot::Finished(result)=>{
            assert(*slot==Slot::<R,W>::Taken);
            // CHECKED_RELEASE
            (Some(result),unused)
        }
        _=>{assert(false);(None,unused)}
    }
}

// A waiter may poll the join inside wake_selected, or later. It may
// also have prepared an observer while the result was still pending.
#[verifier::spinoff_prover]
fn publish_reply<S,J,T,W>(cache:&mut Vec<Spare<S,J>>,deferred:&mut Option<Spare<S,J>>,
        parts:Parts<S,J>,observer:Option<W>,value:Result<T,()>,next:Option<W>,
        nested:bool,width:usize,exclusive:bool,prior:bool,current:bool)
        ->(out:(Result<T,()>,Result<Option<W>,Result<T,()>>,Option<W>))
    requires bounded(old(cache)@,*old(deferred)),!parts.join.1,nested ==> observer.is_some(),
    ensures out==(value,Ok(observer),next),bounded(final(cache)@,*final(deferred)),
        nested ==> final(cache)@==old(cache)@ && *final(deferred)==*old(deferred),
{
    let mut slot=Slot::Waiting(observer);
    let success=value.is_ok();
    let notification=join::finish(&mut slot,value);
    if success && !nested {
        let late=join::finish(&mut slot,Err(()));
        assert(late==Err(Err(())));
    }
    let mut handle=Some(parts);
    let (result,unused)=consume_reply(&mut slot,&mut handle,next,cache,deferred,
        nested,width,exclusive,prior,current,Ghost(value));
    if success && nested {
        let late=join::finish(&mut slot,Err(()));
        assert(late==Err(Err(())));
    }
    assert(slot==Slot::<Result<T,()>,W>::Taken);
    (result.unwrap(),notification,unused)
}
}

verus! {
// WITHDRAW_STEP

#[verifier::spinoff_prover]
fn unregister<S,J,R,W>(parts:&mut Option<Parts<S,J>>,slot:&mut Slot<R,W>)->(out:Option<Slot<R,W>>)
    ensures final(parts).is_none(),
        if old(parts).is_some() {
            *final(slot)==Slot::<R,W>::Taken && out==Some(*old(slot))
        } else {
            *final(slot)==*old(slot) && out.is_none()
        },
{
    // UNREGISTER_BODY
}

#[verifier::spinoff_prover]
fn abandon_reply<S,J,T,W>(parts:Parts<S,J>,value:Result<T,()>,observer:Option<W>,early:bool)
        ->(out:(Slot<Result<T,()>,W>,Result<Option<W>,Result<T,()>>))
    ensures if early {
        out==(Slot::<Result<T,()>,W>::Waiting(observer),Err(value))
    } else {
        out==(Slot::<Result<T,()>,W>::Finished(value),Ok(observer))
    },
{
    let mut slot=Slot::Waiting(observer);
    let mut handle=Some(parts);
    let success=value.is_ok();
    let (abandoned,notify)=if early {
        let old=unregister(&mut handle,&mut slot);
        let result=join::finish(&mut slot,value);
        (old,result)
    } else {
        let result=join::finish(&mut slot,value);
        let old=unregister(&mut handle,&mut slot);
        (old,result)
    };
    assert(slot==Slot::<Result<T,()>,W>::Taken);
    let again=unregister(&mut handle,&mut slot);
    assert(again.is_none());
    if success {
        let fallback=join::finish(&mut slot,Err(()));
        assert(fallback==Err(Err(())));
    }
    (abandoned.unwrap(),notify)
}
}
