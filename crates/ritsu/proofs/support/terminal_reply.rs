// Generated in the linked worker module by scripts/vacancy-proof.py.
// The poll and destructor outcomes represent returning user callbacks.
mod terminal {
use super::super::{Action,Fleet,Job,Slot,concurrent,consistent,follows,observe,
    owes_result,resolve_after_refill};
use std::task::Poll;
use vstd::prelude::*;

// CLIENT_PANICS

verus! {
// CLIENT_SINK

// A complete or panicking poll enters Submitted::settle. A replacement
// job can hold the released seat before the old observer gets its reply.
// Return cleanup tokens instead of invoking arbitrary Drop code here.
#[verifier::spinoff_prover]
fn settle_refilled<T,P,B,O>(worker:&mut Option<Option<B>>,live:&mut usize,observer:O,
        observed:Result<Poll<T>,P>,destruction:Result<(),P>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,Option<O>,Sink<T,P>))
    requires observed!=Ok(Poll::Pending),states.len()==events.len()+1,
        consistent(states[0],cap),follows(states,events,cap),owes_result(states[0],j,w),
        *old(live)==states[0].workers[w].live+1,
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),*final(live)+1==*old(live),
        out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==Some(observer),selected(out.2,Some(observed),destruction),
{
    // CLIENT_POLL
    // CLIENT_SETTLE
    let (first,unused)=observe(&mut reply,None);
    let (again,extra)=observe(&mut reply,None);
    assert(again==Slot::<ResultSlot<T,P>,O>::Taken);
    let Slot::Finished(owned)=first else {assert(false);unreachable!()};
    let receipt=Sink{returned:true,result:Some(owned),rejected:displaced,extra:secondary};
    (retired,parent,receipt)
}
}
}
