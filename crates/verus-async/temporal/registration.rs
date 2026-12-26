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
use vstd::simple_pptr::PPtr;
use super::{Handshake,Phase,transition,valid as handshake_valid,preservation,register,claim};
include!("../../verus-memory/proofs/publication.rs");
include!("../../ritsu/src/oneshot_steps.rs");

macro_rules! checked_once {
    (fn complete<T,W>($s:ident:&mut Slot<T>,$w:ident:&mut Option<W>,$v:ident:T)->(Result<(),T>,Option<W>) $publish:block
     fn retire<T,W>($a:ident:&mut Slot<T>,$b:ident:&mut Option<W>)->(Slot<T>,Option<W>) $retire:block
     fn poll_once<T,W>($m:ident:&mut Slot<T>,$q:ident:&mut Option<W>,$n:ident:W)
        ->(Result<T,TryTakeError>,Option<W>,Option<W>) $poll:block) => {
        verus! {
            fn complete<T,W>($s:&mut Slot<T>,$w:&mut Option<W>,$v:T)->(out:(Result<(),T>,Option<W>))
                ensures published(*old($s),$v,*final($s),out.0),out.1==*old($w),final($w).is_none(),
                    exclusive(*final($s),*final($w)),
            $publish

            fn retire<T,W>($a:&mut Slot<T>,$b:&mut Option<W>)->(out:(Slot<T>,Option<W>))
                ensures out==(*old($a),*old($b)),*final($a)==Slot::<T>::Closed,final($b).is_none(),
                    exclusive(*final($a),*final($b)),
            $retire

            fn poll_once<T,W>($m:&mut Slot<T>,$q:&mut Option<W>,$n:W)
                ->(out:(Result<T,TryTakeError>,Option<W>,Option<W>))
                ensures taken(*old($m),*final($m),out.0),out.1==*old($q),
                    exclusive(*final($m),*final($q)),
                    if *old($m)==Slot::<T>::Empty {
                        *final($q)==Some($n) && out.2.is_none()
                    } else {
                        final($q).is_none() && out.2==Some($n)
                    },
            $poll
        }
    }
}
oneshot_steps!(checked_once);
include!("../temporal/poll_failure.rs");
include!("../temporal/oneshot_session.rs");

verus! {
// One lock interval implements two abstract cuts. Its intermediate
// obligation cannot race another call to the same slot.
fn resolve<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>,value:Option<T>,Ghost(s):Ghost<Handshake>)
    ->(out:Option<W>)
    requires handshake_valid(s),!s.resolved,*old(slot)==Slot::<T>::Empty,
        s.registered==old(waiting).is_some(),
    ensures *final(slot)==match value {Some(v)=>Slot::Full(v),None=>Slot::Closed},
        out==*old(waiting),final(waiting).is_none(),
        ({
            let mid=Handshake{resolved:true,owed:true,..s};
            let t=Handshake{registered:final(waiting).is_some(),owed:false,in_flight:out.is_some(),..mid};
            transition(s,mid) && transition(mid,t) && handshake_valid(t)
                && (s.phase==Phase::Waiting ==> out.is_some())
        }),
{
    let observer=match value {
        Some(v) => {let (sent,wake)=complete(slot,waiting,v);assert(sent.is_ok());wake}
        None => {let (old_slot,wake)=retire(slot,waiting);assert(old_slot==Slot::<T>::Empty);wake}
    };
    proof {
        let mid=Handshake{resolved:true,owed:true,..s};
        preservation(s,mid);
        preservation(mid,Handshake{registered:false,owed:false,in_flight:s.registered,..mid});
    }
    observer
}

fn check<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>,wake:W,Ghost(s):Ghost<Handshake>)
    -> (out:(Result<T,TryTakeError>,Option<W>,Option<W>))
    requires handshake_valid(s),s.phase==Phase::Idle || s.phase==Phase::Waiting,
        s.resolved==(*old(slot)!=Slot::<T>::Empty),s.registered==old(waiting).is_some(),
    ensures taken(*old(slot),*final(slot),out.0),
        (out.0==Err::<T,_>(TryTakeError::Empty))==!s.resolved,
        out.1==*old(waiting),out.2==if s.resolved {Some(wake)} else {None},
        *final(waiting)==if s.resolved {None} else {Some(wake)},
        ({
            let mid=Handshake{phase:Phase::Checking,registered:true,notified:false,..s};
            let t=Handshake{phase:if s.resolved {Phase::Done} else {Phase::Waiting},
                registered:final(waiting).is_some(),..mid};
            transition(s,mid) && transition(mid,t) && handshake_valid(t)
        }),
{
    let out=poll_once(slot,waiting,wake);
    proof {
        let mid=Handshake{phase:Phase::Checking,registered:true,notified:false,..s};
        preservation(s,mid);
        preservation(mid,Handshake{phase:if s.resolved {Phase::Done} else {Phase::Waiting},
            registered:!s.resolved,..mid});
    }
    out
}

// After every fused public transition, a stored observer implies an
// empty slot. Receiver Drop can retire a payload or an observer, never
// both. The sender may still hold the detached observer after unlock.
spec fn exclusive<T,W>(slot:Slot<T>,waiting:Option<W>)->bool {
    waiting.is_some() ==> slot==Slot::<T>::Empty
}
fn receiver_drop<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>)->(out:(Slot<T>,Option<W>))
    requires exclusive(*old(slot),*old(waiting)),
    ensures *final(slot)==Slot::<T>::Closed,final(waiting).is_none(),
        out==(*old(slot),*old(waiting)),out.0 is Full ==> out.1.is_none(),
        out.1.is_some() ==> out.0==Slot::<T>::Empty,
{
    retire(slot,waiting)
}

fn drop_race<T,W>(value:T,observer:W,prior:W,early:bool)->(out:(T,W,W))
    ensures out==(value,observer,prior),
{
    let (v,Tracked(pv))=PPtr::new(value);
    let (w,Tracked(pw))=PPtr::new(observer);
    let (old_w,Tracked(po))=PPtr::new(prior);
    let mut slot=Slot::Empty;
    let mut waiting=None;
    let first=poll_once(&mut slot,&mut waiting,old_w);
    assert(first.1.is_none() && first.2.is_none());
    let next=poll_once(&mut slot,&mut waiting,w);
    let prior=next.1.unwrap().into_inner(Tracked(po));
    let (response,retired)=if early {
        let (empty,held)=receiver_drop(&mut slot,&mut waiting);
        assert(empty==Slot::Empty);
        let (result,unused)=complete(&mut slot,&mut waiting,v);
        assert(unused.is_none());
        (result.unwrap_err(),held.unwrap())
    } else {
        let (result,held)=complete(&mut slot,&mut waiting,v);
        assert(result.is_ok());
        let (response,unused)=receiver_drop(&mut slot,&mut waiting);
        assert(unused.is_none());
        let value=match response { Slot::Full(v)=>v,_=>{assert(false);v} };
        (value,held.unwrap())
    };
    (response.into_inner(Tracked(pv)),retired.into_inner(Tracked(pw)),prior)
}

// A disconnected sender must recover its own payload. Dropping a receiver
// returns both residual resources without invoking a callback under lock.
fn disconnect<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>,late:T)
    -> (out:(Slot<T>,Option<W>,T))
    requires !(*old(slot) is Full),
    ensures out==(*old(slot),*old(waiting),late),
        *final(slot)==Slot::<T>::Closed,final(waiting).is_none(),
{
    let (retired,old_waker)=retire(slot,waiting);
    let (result,wake)=complete(slot,waiting,late);
    assert(wake.is_none());
    (retired,old_waker,result.unwrap_err())
}
}
}
include!("../../ritsu/src/primitives/finish_steps.rs");
include!("../../ritsu/proofs/shared/finish.rs");
include!("../temporal/observer.rs");
