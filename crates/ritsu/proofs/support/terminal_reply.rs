// Generated in the linked worker module by scripts/vacancy-proof.py.
// The poll and destructor outcomes represent returning user callbacks.
mod terminal {
use super::super::{Action,Fleet,Job,Slot,concurrent,consistent,follows,observe,
    owes_result,resolve_after_refill,resolve_pair,withdraw_pair,Event,release_interval,
    allowed,evolve,preserve,ties,resolution,polling_right,ready_right,cleared_right,taken_right,
    queue_or_join,dispatch};
use std::task::Poll;
use vstd::prelude::*;

// CLIENT_PANICS

verus! {
// CLIENT_SINK

enum Destination { Worker, Handle, Caller }

spec fn settled(f:Fleet,j:Job)->Fleet {
    let p=evolve(f,j,Action::Local(Event::Wake,resolution(polling_right())));
    let ready=evolve(p,j,Action::Local(Event::Ready,ready_right()));
    let cleared=evolve(ready,j,Action::Local(Event::Wake,cleared_right()));
    evolve(cleared,j,Action::Local(Event::Wake,taken_right()))
}

// On withdrawal before publication there is no public Finished slot.
// Publication and disposal form one abstract step in that case. The
// concrete worker receives the rejected value in the same transition.
#[verifier::spinoff_prover]
proof fn consume_released(f:Fleet,cap:nat,j:Job,w:nat,other:Job)
    requires consistent(f,cap),owes_result(f,j,w),f.workers[w].held.contains(other),
    ensures ({
        let done=settled(f,j);
        &&& consistent(done,cap) && done.workers==f.workers
        &&& done.jobs[other]==f.jobs[other]
        &&& done.jobs[j].rights==taken_right() && !allowed(done,cap,j,Action::Release)
    }),
{
    assert(ties(f,w,j));
    assert(j!=other);
    let p=evolve(f,j,Action::Local(Event::Wake,resolution(polling_right())));
    let ready=evolve(p,j,Action::Local(Event::Ready,ready_right()));
    let cleared=evolve(ready,j,Action::Local(Event::Wake,cleared_right()));
    assert(queue_or_join(polling_right(),resolution(polling_right())));
    preserve(f,cap,j,Action::Local(Event::Wake,resolution(polling_right())));
    assert(dispatch(resolution(polling_right()),Event::Ready,ready_right()));
    preserve(p,cap,j,Action::Local(Event::Ready,ready_right()));
    assert(queue_or_join(ready_right(),cleared_right()));
    preserve(ready,cap,j,Action::Local(Event::Wake,cleared_right()));
    assert(queue_or_join(cleared_right(),taken_right()));
    preserve(cleared,cap,j,Action::Local(Event::Wake,taken_right()));
}

#[verifier::spinoff_prover]
fn deliver<R,B,O>(worker:&mut Option<Option<B>>,result:R,observer:O,early:bool,late:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,(Option<O>,Option<O>),Destination,R))
    requires states.len()==events.len()+1,
        consistent(states[0],cap),follows(states,events,cap),owes_result(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==if early {(Some(observer),None)} else {(None,Some(observer))},
        out.2==if early {Destination::Worker} else if late {Destination::Handle} else {Destination::Caller},
        out.3==result,({
            let done=settled(states[events.len() as int],j);
            &&& consistent(done,cap) && done.jobs[j].rights==taken_right()
            &&& !allowed(done,cap,j,Action::Release) && done.workers[w].held.contains(other)
        }),
{
    proof {
        release_interval(states,events,events.len(),j,w,cap);
        consume_released(states[events.len() as int],cap,j,w,other);
    }
    if early {
        let mut slot=Slot::<R,O>::Waiting(Some(observer));
        let (wake,prior)=withdraw_pair(worker,&mut slot);
        let Slot::Waiting(removed)=prior else {assert(false);unreachable!()};
        let (stale,rejected)=resolve_pair(worker,&mut slot,result);
        assert(stale.is_none() && slot==Slot::<R,O>::Taken);
        let Err(value)=rejected else {assert(false);unreachable!()};
        return (wake,(removed,None),Destination::Worker,value);
    }
    let (retired,parent,mut reply)=resolve_after_refill(worker,result,observer,
        Ghost(states),Ghost(events),Ghost(cap),Ghost(j),Ghost(w),Ghost(other));
    let (first,dest)=if late {
        let (stale,prior)=withdraw_pair(worker,&mut reply);
        assert(stale.is_none());
        (prior,Destination::Handle)
    } else {
        let (prior,unused)=observe(&mut reply,None);
        (prior,Destination::Caller)
    };
    let (again,extra)=observe(&mut reply,None);
    assert(again==Slot::<R,O>::Taken);
    let Slot::Finished(owned)=first else {assert(false);unreachable!()};
    (retired,(None,parent),dest,owned)
}


// A complete or panicking poll enters Submitted::settle. A replacement
// job can hold the released seat before the old observer gets its reply.
// Return cleanup tokens instead of invoking arbitrary Drop code here.
#[verifier::spinoff_prover]
fn settle_refilled<T,P,B,O>(worker:&mut Option<Option<B>>,live:&mut usize,observer:O,
        observed:Result<Poll<T>,P>,destruction:Result<(),P>,early:bool,late:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,(Option<O>,Option<O>),Sink<T,P>,Destination))
    requires observed!=Ok(Poll::Pending),states.len()==events.len()+1,
        consistent(states[0],cap),follows(states,events,cap),owes_result(states[0],j,w),
        *old(live)==states[0].workers[w].live+1,
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),*final(live)+1==*old(live),
        out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==if early {(Some(observer),None)} else {(None,Some(observer))},
        selected(out.2,Some(observed),destruction),
        out.3==if early {Destination::Worker} else if late {Destination::Handle} else {Destination::Caller},
        consistent(settled(states[events.len() as int],j),cap),
        settled(states[events.len() as int],j).jobs[j].rights==taken_right(),
        settled(states[events.len() as int],j).workers[w].held.contains(other),
{
    // CLIENT_POLL
    // CLIENT_SETTLE
    let receipt=Sink{returned:true,result:Some(owned),rejected:displaced,extra:secondary};
    (retired,marks,receipt,destination)
}
}
}
