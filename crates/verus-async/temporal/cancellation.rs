// A continuously interested listener after the sticky flag flips. The
// subscriber may still hold the map lock after observing the old flag.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/cancellation.rs");

verus! {
enum Phase { Installing, Attached, Detached, Notified, Observed }
struct Listener { phase:Phase, older:nat }

spec fn install()->ActionPred<Listener> {
    |s:Listener,t:Listener| s.phase==Phase::Installing && t==Listener{phase:Phase::Attached,..s}
}
spec fn detach_batch()->ActionPred<Listener> {
    |s:Listener,t:Listener| s.phase==Phase::Attached && t==Listener{phase:Phase::Detached,..s}
}
spec fn deliver()->ActionPred<Listener> {
    |s:Listener,t:Listener| s.phase==Phase::Detached && t==if s.older==0 {
        Listener{phase:Phase::Notified,..s}
    } else {
        Listener{older:(s.older-1) as nat,..s}
    }
}
spec fn observe_flag()->ActionPred<Listener> {
    |s:Listener,t:Listener| (s.phase==Phase::Notified || s.phase==Phase::Observed) && t==Listener{phase:Phase::Observed,..s}
}
spec fn winner()->ActionPred<Listener> {
    |s:Listener,t:Listener| match s.phase {
        Phase::Attached => detach_batch()(s,t),
        Phase::Detached => deliver()(s,t),
        Phase::Observed | Phase::Notified => s==t,
        _ => false,
    }
}
spec fn next()->ActionPred<Listener> {
    |s:Listener,t:Listener| {
        ||| s==t
        ||| install()(s,t)
        ||| winner()(s,t)
        ||| s.phase==Phase::Attached && t.phase==s.phase && t.older<=s.older
        // A spurious repoll can observe the flag before wake delivery.
        ||| s.phase!=Phase::Installing && t==Listener{phase:Phase::Observed,..s}
    }
}
spec fn outstanding(s:Listener)->nat {
    match s.phase {
        Phase::Installing | Phase::Attached => s.older+2,
        Phase::Detached => s.older+1,
        _ => 0,
    }
}
spec fn pending(n:nat)->StatePred<Listener> {
    |s:Listener|s.phase!=Phase::Installing && outstanding(s)<=n
}
spec fn registering(n:nat)->StatePred<Listener> {
    |s:Listener|s.phase==Phase::Installing && outstanding(s)<=n
}
spec fn done()->StatePred<Listener> {
    |s:Listener|s.phase==Phase::Observed
}

proof fn progress(model:TempPred<Listener>,bound:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(install())),model.entails(weak_fairness(winner())),
        model.entails(weak_fairness(observe_flag())),
    ensures model.entails(lift_state(registering(bound)).leads_to(lift_state(done()))),
        model.entails(lift_state(pending(bound)).leads_to(lift_state(done()))),
{
    let p=|n:nat|lift_state(pending(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=pending(n);
        let b=pending((n-1) as nat);
        assert forall|s:Listener| #[trigger] a(s) implies enabled(winner())(s) by {
            let t=match s.phase {
                Phase::Attached=>Listener{phase:Phase::Detached,..s},
                Phase::Detached=>if s.older==0 {Listener{phase:Phase::Notified,..s}}
                    else {Listener{older:(s.older-1) as nat,..s}},
                _=>s,
            };
            assert(winner()(s,t));
        }
        assert forall|s:Listener,t:Listener|a(s) && #[trigger] next()(s,t)
            implies a(t) && (winner()(s,t) ==> b(t)) by {}
        wf1(model,next(),winner(),a,b);
    }
    leads_to_rank_step_one(model,p);
    let before=registering(bound);
    assert forall|s:Listener| #[trigger] before(s) implies enabled(install())(s) by {
        assert(install()(s,Listener{phase:Phase::Attached,..s}));
    }
    wf1(model,next(),install(),before,pending(bound));
    let waiting=pending(0);
    assert forall|s:Listener| #[trigger] waiting(s) implies enabled(observe_flag())(s) by {
        assert(observe_flag()(s,Listener{phase:Phase::Observed,..s}));
    }
    wf1(model,next(),observe_flag(),waiting,done());
    assert(model.entails(p(bound).leads_to(p(0))));
    leads_to_trans(model,p(bound),p(0),lift_state(done()));
    leads_to_trans(model,lift_state(before),p(bound),lift_state(done()));
}
}

verus! {
spec fn at<W>(q:Map<u128,W>,id:u128,phase:Phase)->Listener {
    Listener{phase,older:ahead(q,id).len()}
}

// The subscriber holds the map lock from its false recheck through
// insertion. The winning exchange may happen in that interval. A second
// caller cannot detach the batch even after the subscriber unlocks.
fn overlap<W>(q:&mut BTreeMap<u128,W>,counter:&mut u128,observer:W)
    -> (batch:BTreeMap<u128,W>)
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(counter)),*old(counter)<u128::MAX,
    ensures btree_map_wf(&batch),batch@==old(q)@.insert(*old(counter),observer),
        final(q)@==Map::<u128,W>::empty(),*final(counter)==*old(counter)+1,
        install()(at(old(q)@,*old(counter),Phase::Installing),
                  at(batch@,*old(counter),Phase::Attached)),
        detach_batch()(at(batch@,*old(counter),Phase::Attached),
                       at(batch@,*old(counter),Phase::Detached)),
{
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let seen=flag.load(Tracked(&state));
    let previous=flag.swap(Tracked(&mut state),true);
    let mut ticket=None;
    let enrolled=sticky_broadcast!(listen seen,observer,poll_retry(q,counter,&mut ticket,observer,false));
    assert(!enrolled.0 && enrolled.1.is_none());
    let id=ticket.unwrap();
    assert(id==*old(counter));
    assert(ahead(q@,id) =~= ahead(old(q)@,id));
    let later=cancel_once(&flag,Tracked(&mut state),q);
    assert(later.is_none());
    sticky_broadcast!(publish previous,detach(q)).unwrap()
}

// Each nonempty iteration of the detached map's ordered traversal either
// removes a predecessor or obtains the selected callback. Returning from
// the callback (or its unwind handler) is part of publisher fairness.
fn callback<W>(q:&mut BTreeMap<u128,W>,id:u128)->(out:(u128,W))
    requires btree_map_wf(old(q)),old(q)@.contains_key(id),
    ensures btree_map_wf(final(q)),
        deliver()(at(old(q)@,id,Phase::Detached),
            if out.0==id {at(old(q)@,id,Phase::Notified)} else {at(final(q)@,id,Phase::Detached)}),
        out.0==id ==> out.1==old(q)@[id],
        out.0!=id ==> final(q)@.contains_key(id),
{
    service(q,id)
}

fn observed<W>(flag:&PAtomicBool,Tracked(state):Tracked<&PermissionBool>,
        q:&mut BTreeMap<u128,W>,counter:&mut u128,id:u128,latest:W)->(out:(bool,Option<W>))
    requires state.id()==flag.id(),state.value(),btree_map_wf(old(q)),fresh(old(q)@,*old(counter)),
    ensures final(q)@==old(q)@,*final(counter)==*old(counter),out==(true,Some(latest)),
        observe_flag()(at(old(q)@,id,Phase::Notified),at(final(q)@,id,Phase::Observed)),
{
    let mut ticket=Some(id);
    poll_token(flag,Tracked(state),q,counter,&mut ticket,latest)
}
}
