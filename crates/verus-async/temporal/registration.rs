// Bring the existing one-shot handshake and its invariant into this
// temporal client. No executor-specific fairness is inferred from safety.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../proofs/registration.rs");
include!("../src/waiter.rs");

macro_rules! checked_waiter {
    (pub fn register<W>($c:ident:&mut Option<W>, $w:ident:W)->Option<W> $register:block
     pub fn claim<W>($q:ident:&mut Option<W>)->Option<W> $claim:block) => {
        verus! {
            fn register<W>($c:&mut Option<W>, $w:W)->(old_observer:Option<W>)
                ensures old_observer==*old($c), *final($c)==Some($w),
            $register
            fn claim<W>($q:&mut Option<W>)->(out:Option<W>)
                ensures out==*old($q), final($q).is_none(),
            $claim
        }
    }
}
waiter_transitions!(checked_waiter);

verus! {
// A resolved waiter can advance via a spurious poll, claim of its
// observer, delivery, or completion of a poll already in progress.
spec fn cost(s:Handshake) -> nat {
    match s.phase {
        Phase::Done => 0,
        Phase::Checking => 1,
        Phase::Idle => 2,
        Phase::Waiting => if s.notified {2} else if s.in_flight {3} else {4},
    }
}
spec fn next() -> ActionPred<Handshake> {
    |s:Handshake,t:Handshake| s==t || transition(s,t)
}

// Required service at each stage. A completed operation can stutter.
// Active senders must claim pending notifications and callbacks must
// run. The consumer must be polled initially and after notification.
spec fn service(s:Handshake) -> Handshake {
    match s.phase {
        Phase::Idle => Handshake{phase:Phase::Checking,registered:true,notified:false,..s},
        Phase::Checking => Handshake{phase:Phase::Done,registered:false,..s},
        Phase::Waiting => if s.notified {
            Handshake{phase:Phase::Checking,registered:true,notified:false,..s}
        } else if s.in_flight {
            Handshake{in_flight:false,notified:true,..s}
        } else {
            Handshake{owed:false,registered:false,in_flight:s.registered,..s}
        },
        Phase::Done => s,
    }
}
spec fn scheduled() -> ActionPred<Handshake> {
    |s:Handshake,t:Handshake| valid(s) && s.resolved && t==service(s)
}
spec fn within(bound:nat) -> StatePred<Handshake> {
    |s:Handshake| valid(s) && s.resolved && cost(s)<=bound
}

proof fn step(s:Handshake,t:Handshake)
    requires valid(s),s.resolved,next()(s,t),
    ensures valid(t),t.resolved,cost(t)<=cost(s),
        scheduled()(s,t) ==> cost(t)<cost(s) || cost(t)==0,
{
    if s!=t { preservation(s,t); }
}

proof fn resolved_progress(model:TempPred<Handshake>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(scheduled())),
    ensures model.entails(lift_state(within(4)).leads_to(lift_state(within(0)))),
        forall|s:Handshake| #[trigger] within(4)(s)==(valid(s) && s.resolved),
        forall|s:Handshake| #[trigger] within(0)(s)==(valid(s) && s.resolved && s.phase==Phase::Done),
{
    let p=|n:nat| lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(n);
        let b=within((n-1) as nat);
        assert forall|s:Handshake| #[trigger] a(s) implies enabled(scheduled())(s) by {
            assert(next()(s,service(s)));
            assert(scheduled()(s,service(s)));
        }
        assert forall|s:Handshake,t:Handshake| a(s) && #[trigger] next()(s,t)
            implies a(t) && (scheduled()(s,t) ==> b(t)) by { step(s,t); }
        wf1(model,next(),scheduled(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(4).leads_to(p(0))));
}
}

verus! {
// The physical observer slot and the abstract registration flag relate
// at mutex cuts. Replacement returns the previous observer to the caller.
fn start_poll<W>(cell:&mut Option<W>, w:W, Ghost(s):Ghost<Handshake>)
    -> (out:Option<W>)
    requires valid(s), s.registered==old(cell).is_some(),
        s.phase==Phase::Idle || s.phase==Phase::Waiting,
    ensures out==*old(cell), *final(cell)==Some(w),
        ({
            let t=Handshake{phase:Phase::Checking,registered:final(cell).is_some(),notified:false,..s};
            transition(s,t) && valid(t)
        }),
{
    let prior=register(cell,w);
    proof { preservation(s,Handshake{phase:Phase::Checking,registered:true,notified:false,..s}); }
    prior
}

fn sender_claim<W>(cell:&mut Option<W>,Ghost(s):Ghost<Handshake>)
    -> (out:Option<W>)
    requires valid(s),s.owed,s.registered==old(cell).is_some(),
    ensures out==*old(cell),final(cell).is_none(),
        ({
            let t=Handshake{owed:false,registered:final(cell).is_some(),in_flight:out.is_some(),..s};
            transition(s,t) && valid(t)
            && (s.phase==Phase::Waiting && !s.notified ==> scheduled()(s,t) && out.is_some())
        }),
{
    let out=claim(cell);
    proof { preservation(s,Handshake{owed:false,registered:false,in_flight:s.registered,..s}); }
    out
}

// Both successful poll cleanup and cancellation retire the current
// observer. A callback may already have been taken by the publisher.
fn unregister<W>(cell:&mut Option<W>,Ghost(s):Ghost<Handshake>)
    -> (out:Option<W>)
    requires valid(s),s.registered==old(cell).is_some(),
    ensures out==*old(cell),final(cell).is_none(),
        ({
            let t=Handshake{phase:Phase::Done,registered:final(cell).is_some(),..s};
            transition(s,t) && valid(t)
        }),
{
    let out=claim(cell);
    proof { preservation(s,Handshake{phase:Phase::Done,registered:false,..s}); }
    out
}

proof fn callback_delivery(s:Handshake)
    requires valid(s), s.in_flight,
    ensures ({
        let t=Handshake{in_flight:false,notified:true,..s};
        transition(s,t) && valid(t)
        && (s.phase==Phase::Waiting && !s.notified ==> scheduled()(s,t))
    }),
{
    preservation(s,Handshake{in_flight:false,notified:true,..s});
}
}

mod publication {
use super::{Handshake,Phase,transition,valid as handshake_valid,preservation};
include!("../../verus-memory/proofs/publication.rs");
verus! {
// Publication and abandonment are separate from claiming the observer.
// A live receiver still holding the slot observes the exact sent value.
fn resolve<T>(slot:&mut Slot<T>, value:Option<T>, Ghost(s):Ghost<Handshake>)
    requires handshake_valid(s),!s.resolved,*old(slot)==Slot::<T>::Empty,
    ensures *final(slot)==match value {Some(v)=>Slot::Full(v),None=>Slot::Closed},
        ({
            let t=Handshake{resolved:*final(slot)!=Slot::<T>::Empty,owed:true,..s};
            transition(s,t) && handshake_valid(t)
        }),
{
    match value {
        Some(v) => { let sent=publish(slot,v); assert(sent.is_ok()); }
        None => { let empty=close(slot); assert(empty==Slot::<T>::Empty); }
    }
    proof { preservation(s,Handshake{resolved:true,owed:true,..s}); }
}

// A ready recheck still needs unregister. Observer claim may interleave
// before that cleanup. No unresolved recheck may report completion.
fn check<T>(slot:&mut Slot<T>, Ghost(s):Ghost<Handshake>) -> (out:Result<T,TryTakeError>)
    requires handshake_valid(s),s.phase==Phase::Checking,s.resolved==(*old(slot)!=Slot::<T>::Empty),
    ensures taken(*old(slot),*final(slot),out),
        (out==Err::<T,_>(TryTakeError::Empty))==!s.resolved,
        !s.resolved ==> ({
            let t=Handshake{phase:Phase::Waiting,..s};
            transition(s,t) && handshake_valid(t)
        }),
{
    let out=take(slot);
    if matches!(out,Err(TryTakeError::Empty)) {
        proof { preservation(s,Handshake{phase:Phase::Waiting,..s}); }
    }
    out
}
}
}
