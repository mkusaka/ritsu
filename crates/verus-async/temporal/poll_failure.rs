// The control stream has failed. No new key can enter this detached
// batch. BTreeMap::into_values visits keys in increasing order. We
// assume its iterator corresponds to removing the least remaining key.
mod failed_poll {
include!("../../ritsu/proofs/poll_owner.rs");
use super::{Slot,complete,poll_once,resolve,Handshake,handshake_valid};
mod service {
    include!("service.rs");
    verus! {
        fn visit<T>(m:&mut std::collections::BTreeMap<u64,T>,key:u64,target:u64)->(item:T)
            requires vstd::std_specs::btree::btree_map_wf(old(m)),old(m)@.contains_key(key),
                old(m)@.contains_key(target),
                forall|j:u64| #[trigger] old(m)@.contains_key(j) ==> key<=j,
            ensures handoff()(Wait::Queued(super::earlier(old(m)@,target).len()),
                if key==target {Wait::Selected}
                else {Wait::Queued(super::earlier(final(m)@,target).len())}),
                item==old(m)@[key],
        {
            super::step(m,key,target)
        }
        proof fn progress<T>(model:TempPred<Wait>,m:Map<u64,T>,target:u64)
            requires model.entails(always(lift_action(next()))),
                model.entails(weak_fairness(handoff())),model.entails(weak_fairness(observe())),
            ensures model.entails(lift_state(queued(super::earlier(m,target).len())).leads_to(lift_state(consumed()))),
        { eventual_observation(model,super::earlier(m,target).len()); }
    }
}
verus! {
spec fn earlier<T>(m:Map<u64,T>,target:u64)->Set<u64>{
    m.dom().filter(|k:u64|k<target)
}
fn detach<T>(s:&mut bool,live:&mut BTreeMap<u64,T>,target:u64)->(out:BTreeMap<u64,T>)
    requires !*old(s),btree_map_wf(old(live)),old(live)@.contains_key(target),
    ensures *final(s),btree_map_wf(&out),out@==old(live)@,final(live)@.is_empty(),
{
    let batch=fail_poll(s,live);
    let late=retire(live,target);
    assert(late.is_none());
    batch
}
fn step<T>(batch:&mut BTreeMap<u64,T>,key:u64,target:u64)->(out:T)
    requires btree_map_wf(old(batch)),old(batch)@.contains_key(key),
        old(batch)@.contains_key(target),
        forall|j:u64| #[trigger] old(batch)@.contains_key(j) ==> key<=j,
    ensures btree_map_wf(final(batch)),out==old(batch)@[key],
        final(batch)@==old(batch)@.remove(key),
        if key==target {earlier(old(batch)@,target).len()==0}
        else {earlier(final(batch)@,target).len()+1==earlier(old(batch)@,target).len()
            && final(batch)@.contains_key(target) && final(batch)@[target]==old(batch)@[target]},
{
    let item=retire(batch,key).unwrap();
    proof {
        let a=earlier(old(batch)@,target);
        if key==target {
            assert(a =~= Set::<u64>::empty()) by {
                assert forall|j:u64| #[trigger] a.contains(j) implies false by {
                    assert(old(batch)@.contains_key(j));
                }
            }
        } else {
            assert(a.contains(key));
            assert(earlier(batch@,target) =~= a.remove(key));
        }
    }
    item
}
// Cancellation won after the driver took its snapshot or detached the
// whole batch. The sender must recover the error without a callback.
fn cancelled<T,E,W>(batch:&mut BTreeMap<u64,T>,target:u64,slot:&mut Slot<E>,
    waiting:&mut Option<W>,error:E)->(out:(T,E))
    requires btree_map_wf(old(batch)),old(batch)@.contains_key(target),
        forall|j:u64| #[trigger] old(batch)@.contains_key(j) ==> target<=j,
        *old(slot)==Slot::<E>::Closed,old(waiting).is_none(),
    ensures out==(old(batch)@[target],error),
        final(batch)@==old(batch)@.remove(target),
        *final(slot)==Slot::<E>::Closed,final(waiting).is_none(),
{
    let entry=step(batch,target,target);
    let (result,wake)=complete(slot,waiting,error);
    assert(wake.is_none());
    (entry,result.unwrap_err())
}
fn selected<T,E,W>(batch:&mut BTreeMap<u64,T>,target:u64,slot:&mut Slot<E>,
    waiting:&mut Option<W>,error:E,next:W,Ghost(h):Ghost<Handshake>)->(out:(T,Option<W>,E,W))
    requires btree_map_wf(old(batch)),old(batch)@.contains_key(target),
        forall|j:u64| #[trigger] old(batch)@.contains_key(j) ==> target<=j,
        handshake_valid(h), !h.resolved,h.registered==old(waiting).is_some(),
        *old(slot)==Slot::<E>::Empty,
    ensures out==(old(batch)@[target],*old(waiting),error,next),
        final(batch)@==old(batch)@.remove(target),
        *final(slot)==Slot::<E>::Closed,final(waiting).is_none(),
{
    let entry=step(batch,target,target);
    let wake=resolve(slot,waiting,Some(error),Ghost(h));
    let (result,_,cleanup)=poll_once(slot,waiting,next);
    (entry,wake,result.unwrap(),cleanup.unwrap())
}
}
}
