// One generation of an AtomicWaker slot. Replacing the same Rust Waker
// creates a fresh generation. Only wake() incurs a callback obligation.
// A direct take() transfers the handle to the caller.
mod observer {
use super::{register,claim};
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
use vstd::simple_pptr::PPtr;

verus! {
enum Observer {
    Stored,
    Detached(bool),
    Finished(bool),
}

spec fn detach(wake_only:bool)->ActionPred<Observer>{
    |s:Observer,t:Observer| s==Observer::Stored &&
        (t==Observer::Detached(true) || (!wake_only && t==Observer::Detached(false)))
}
spec fn finish()->ActionPred<Observer>{
    |s:Observer,t:Observer| match s {
        Observer::Detached(wake)=>t==Observer::Finished(wake),
        _=>false,
    }
}
spec fn step(wake_only:bool)->ActionPred<Observer>{
    |s:Observer,t:Observer| s==t || detach(wake_only)(s,t) || finish()(s,t)
}
spec fn stored()->StatePred<Observer>{|s:Observer|s==Observer::Stored}
spec fn detached(wake_only:bool)->StatePred<Observer>{
    |s:Observer|s==Observer::Detached(true) || (!wake_only && s==Observer::Detached(false))
}
spec fn finished(wake_only:bool)->StatePred<Observer>{
    |s:Observer|s==Observer::Finished(true) || (!wake_only && s==Observer::Finished(false))
}

// Wake-only means no unregister or replacement before the claim.
// Subsequent operations may touch the slot arbitrarily under either policy.
proof fn eventual_service(model:TempPred<Observer>,wake_only:bool)
    requires model.entails(always(lift_action(step(wake_only)))),
        model.entails(weak_fairness(detach(wake_only))),
        model.entails(weak_fairness(finish())),
    ensures model.entails(lift_state(stored()).leads_to(lift_state(finished(wake_only)))),
{
    let p=detached(wake_only);
    assert(detach(wake_only)(Observer::Stored,Observer::Detached(true)));
    wf1(model,step(wake_only),detach(wake_only),stored(),p);
    assert forall|s:Observer| #[trigger] p(s) implies enabled(finish())(s) by {
        if let Observer::Detached(w)=s {
            assert(finish()(s,Observer::Finished(w)));
        }
    }
    wf1(model,step(wake_only),finish(),p,finished(wake_only));
    leads_to_trans(model,lift_state(stored()),lift_state(p),lift_state(finished(wake_only)));
}

// A real swap claims the previous registration exactly once. The observer
// output remains owned by that call outside the critical section.
fn displace<W>(slot:&mut Option<W>,replacement:Option<W>,wake:bool)
    -> (out:Option<W>)
    requires wake ==> replacement.is_none(),
    ensures out==*old(slot),*final(slot)==replacement,
        out.is_some() ==> detach(false)(Observer::Stored,Observer::Detached(wake)),
        out.is_some() && wake ==> detach(true)(Observer::Stored,Observer::Detached(true)),
{
    match replacement {
        Some(w)=>register(slot,w),
        None=>claim(slot),
    }
}

enum Instance<W> {
    Original(PPtr<W>),
    Later(W),
}

// Recover the exact original resource after an arbitrary finite number of
// newer registrations and claims. Its detached right never reenters the slot.
fn recover<W>(observer:W,replacement:Option<W>,wake:bool,mut later:Vec<Option<W>>)
    -> (out:W)
    requires wake ==> replacement.is_none(),
    ensures out==observer,
{
    let (ptr,Tracked(owner))=PPtr::new(observer);
    let mut slot=None;
    let first=register(&mut slot,Instance::Original(ptr));
    assert(first.is_none());
    let update=match replacement {Some(w)=>Some(Instance::Later(w)),None=>None};
    let owned=displace(&mut slot,update,wake);
    assert(owned==Some(Instance::Original(ptr)));
    assert(detach(wake)(Observer::Stored,Observer::Detached(wake)));
    while later.len()>0
        invariant slot!=Some(Instance::Original(ptr)),owned==Some(Instance::Original(ptr)),
        decreases later.len(),
    {
        let update=match later.pop().unwrap() {Some(w)=>Some(Instance::Later(w)),None=>None};
        let previous=displace(&mut slot,update,false);
        assert(previous!=Some(Instance::Original(ptr)));
        assert(step(wake)(Observer::Detached(wake),Observer::Detached(wake)));
    }
    assert(finish()(Observer::Detached(wake),Observer::Finished(wake)));
    match owned.unwrap() {
        Instance::Original(p)=>p.into_inner(Tracked(owner)),
        Instance::Later(w)=>{assert(false);w}
    }
}
}
include!("../temporal/observer_history.rs");
}
