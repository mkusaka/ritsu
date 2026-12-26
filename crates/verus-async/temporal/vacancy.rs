// The model begins with the actual detached key set. Repeated closing,
// new arrivals and unrelated work stutter with respect to this snapshot.
use vstd::prelude::*;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../proofs/shared/vacancy.rs");
fn main() {}

verus! {
spec fn service()->ActionPred<Batch> {
    |s:Batch,t:Batch|progress(s,t) || (debt(s)==0 && s==t)
}

spec fn next()->ActionPred<Batch> {
    |s:Batch,t:Batch|s==t || progress(s,t)
}

spec fn within(n:nat)->StatePred<Batch> {
    |s:Batch|separate(s) && debt(s)<=n
}

proof fn can_pay(s:Batch)
    requires separate(s),debt(s)>0,
    ensures enabled(service())(s),
{
    if s.queued.len()>0 {
        let k=s.queued.choose();
        assert(s.queued.contains(k));
        assert(service()(s,dispatch(s,k)));
    } else {
        let k=s.ready.choose();
        assert(s.ready.contains(k));
        assert(service()(s,finished(s,k)));
    }
}

proof fn closed_batch(model:TempPred<Batch>,keys:Set<u64>)
    requires model.entails(always(lift_action(next()))),model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(|s:Batch|s==detached(keys)).leads_to(lift_state(within(0)))),
        forall|s:Batch|#[trigger] within(0)(s)==(s.queued==Set::<u64>::empty() && s.ready==Set::<u64>::empty()),
{
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(n);
        let b=within((n-1) as nat);
        assert forall|s:Batch|#[trigger] a(s) implies enabled(service())(s) by {
            if debt(s)>0 {can_pay(s);} else {assert(service()(s,s));}
        }
        assert forall|s:Batch,t:Batch|a(s) && #[trigger] next()(s,t)
            implies a(t) && (service()(s,t) ==> b(t)) by {
            if progress(s,t) {pay(s,t);}
        }
        wf1(model,next(),service(),a,b);
    }
    leads_to_rank_step_one(model,p);
    let init=|s:Batch|s==detached(keys);
    let n=2*keys.len();
    entails_implies_leads_to(model,lift_state(init),p(n));
    leads_to_trans(model,lift_state(init),p(n),p(0));
    assert forall|s:Batch|#[trigger] within(0)(s)==(s.queued==Set::<u64>::empty() && s.ready==Set::<u64>::empty()) by {
        if within(0)(s) {
            assert(s.queued =~= Set::<u64>::empty());
            assert(s.ready =~= Set::<u64>::empty());
        }
    }
}
}

verus! {
spec fn relay_service()->ActionPred<Relay> {
    |s:Relay,t:Relay|forward_step(s,t) || (remaining(s)==0 && s==t)
}
spec fn relay_next()->ActionPred<Relay> {
    |s:Relay,t:Relay|forward_step(s,t) || s==t
}
spec fn relay_bound(n:nat)->StatePred<Relay> {
    |s:Relay|remaining(s)<=n
}

proof fn cancellation_chain(model:TempPred<Relay>,n:nat)
    requires model.entails(always(lift_action(relay_next()))),model.entails(weak_fairness(relay_service())),
    ensures model.entails(lift_state(relay_bound(2*n)).leads_to(lift_state(relay_bound(0)))),
        forall|s:Relay| #[trigger] relay_bound(0)(s)==(s==Relay::Owed(0) || s==Relay::Claimed),
{
    let p=|k:nat|lift_state(relay_bound(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        let a=relay_bound(k);
        let b=relay_bound((k-1) as nat);
        assert forall|s:Relay|#[trigger] a(s) implies enabled(relay_service())(s) by {
            let t=match s {
                Relay::Owed(m)=>if m>0 {Relay::Chosen((m-1) as nat)} else {s},
                Relay::Chosen(_)=>Relay::Claimed,
                Relay::Claimed=>s,
            };
            assert(relay_service()(s,t));
        }
        assert forall|s:Relay,t:Relay|a(s) && #[trigger] relay_next()(s,t)
            implies a(t) && (relay_service()(s,t) ==> b(t)) by {
            if forward_step(s,t) {relay_decreases(s,t);}
        }
        wf1(model,relay_next(),relay_service(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(2*n).leads_to(p(0))));
    assert forall|s:Relay|#[trigger] relay_bound(0)(s)==(s==Relay::Owed(0) || s==Relay::Claimed) by {
        match s {Relay::Chosen(_)=>{},Relay::Owed(_)=>{},Relay::Claimed=>{}}
    }
}
}
