//! Environment of one operation. No interruption counter, no ordering
//! between a wake, an arrival and a poll. Resources may change on selection.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
#[path = "../proofs/shared/poll.rs"]
mod poll;
#[path = "../src/budget.rs"]
mod budget;
#[path = "../src/waiter.rs"]
mod waiter;
use poll::*;
fn main() {}

verus! {
pub enum Event<W,K,T> {
    Wake, Arrive, Poll(W,Sample<W>,Outcome), Drop(Map<K,T>),
}
pub struct Cut<W,K,T> {
    pub live:bool, pub input:bool, pub held:Map<K,T>, pub last:Event<W,K,T>,
}

pub open spec fn next<W,K,T>() -> ActionPred<Cut<W,K,T>> {
    |s:Cut<W,K,T>, t:Cut<W,K,T>| !s.live && t == s || s.live && match t.last {
        Event::Wake => t.live && t.input == s.input && t.held == s.held,
        Event::Arrive => t.live && t.input,
        Event::Poll(w,sample,report) => {
            &&& checked(w,sample,report)
            &&& t.live == (sample is Pending)
            &&& s.input ==> !(sample is ConfirmedEmpty) && (t.live ==> t.input)
        },
        Event::Drop(receipts) => !t.live && forall|k:K| #[trigger] returned(s.held.get(k),receipts.get(k),t.held.get(k)),
    }
}

pub proof fn every_cut<W,K,T>(s:Cut<W,K,T>,t:Cut<W,K,T>,action:Use)
    requires s.live, next()(s,t),
    ensures match t.last {
        Event::Poll(w,sample,report) => (t.live ==> sample is Pending && sample->Pending_1 == Some(w)
            && report == Outcome::Unknown) && (action != Use::Retry && permits(report,action) ==>
                sample is ConfirmedEmpty && !s.input),
        Event::Drop(receipts) => !t.live && receipts == s.held && t.held.is_empty(),
        _ => t.live,
    },
{
    match t.last {
        Event::Poll(w,sample,report) => safety(w,sample,report,action),
        Event::Drop(receipts) => drop_all(s.held,receipts,t.held),
        _ => {},
    }
}

// Non-vacuity at ANY live cut, including after another interruption or an
// arrival. The two choices are independent at every poll. On exhaustion
// the adapter must commit a self-wake; on a miss use the actual waiter slot.
fn suspend<W,K,T>(Ghost(s):Ghost<Cut<W,K,T>>,mut slot:Option<W>,w:W,left:u32)
    requires s.live,
{
    let (_,park) = budget::charge(left);
    let observer = if park { Some(w) } else { waiter::register(&mut slot,w); slot };
    proof {
        let reason = if left == 0 { Reason::Interrupted } else { Reason::Waiting };
        let sample = Sample::Pending(reason,observer);
        let t = Cut { last:Event::Poll(w,sample,Outcome::Unknown), ..s };
        assert(next()(s,t));
        every_cut(s,t,Use::Idle);
        assert(next()(t,Cut { last:Event::Wake, ..t }));
        assert(next()(t,Cut { last:Event::Arrive, input:true, ..t }));
        let dropped = Cut { last:Event::Drop(t.held), live:false, held:Map::empty(), ..t };
        assert(next()(t,dropped));
    }
}

// Service reaches the source. Separately require that a durable arrival
// suffices for this source; neither premise belongs in safety.
pub open spec fn service<W,K,T>() -> ActionPred<Cut<W,K,T>> {
    |s:Cut<W,K,T>,t:Cut<W,K,T>| s.live && s.input && match t.last {
        Event::Poll(_,Sample::Pending(Reason::Interrupted,_),_) => false,
        Event::Poll(..) => true,
        _ => false,
    }
}

pub open spec fn responsive<W,K,T>() -> ActionPred<Cut<W,K,T>> {
    |s:Cut<W,K,T>,t:Cut<W,K,T>| s.input ==> match t.last {
        Event::Poll(_,Sample::Pending(Reason::Waiting,_),_) => false, _ => true,
    }
}

pub proof fn progress<W,K,T>(model:TempPred<Cut<W,K,T>>)
    requires model.entails(always(lift_action(|s,t| next()(s,t) && responsive()(s,t)))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(|s:Cut<W,K,T>| s.live && s.input).leads_to(
        lift_state(|s:Cut<W,K,T>| !s.live))),
{
    let p = |s:Cut<W,K,T>| s.live && s.input;
    let q = |s:Cut<W,K,T>| !s.live;
    assert forall|s:Cut<W,K,T>| #[trigger] p(s) implies enabled(service())(s) by {
        let t = Cut { live:false, last:Event::Poll(arbitrary(),Sample::Input,Outcome::Input), ..s };
        assert(next()(s,t) && service()(s,t));
    }
    wf1(model,|s,t| next()(s,t) && responsive()(s,t),service(),p,q);
}
}
