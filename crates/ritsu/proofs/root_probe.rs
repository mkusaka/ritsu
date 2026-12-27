// The relaxed flag only shortens a bounded probe. The owner re-enters
// the mutex before dispatch or sleep, even if every observation is stale.
include!("channel_hint.rs");
#[path = "../src/root_probe.rs"]
mod root_probe;
use root_probe::{announce, recheck, spin_allowance, OwnerWait};
#[path = "../src/turn.rs"]
mod turn;
pub(crate) use turn::{choose, Turn};
include!("../../verus-async/src/machine.rs");
define_machine!(verus, [open spec]);
#[path = "../src/dispatch_steps.rs"]
mod dispatch_steps;
pub(crate) use dispatch_steps::{enqueue_task, finish_pending, next_turn, release_index, take_job};
use std::collections::VecDeque;

verus! {
// The root and task queue here are the real mutex-protected observations
// after the spin. There is no relation to the advisory sample sequence.
fn after_probe<T>(budget:u16,misses:&mut u16,samples:&Vec<bool>,root:bool,q:&mut VecDeque<T>)
    ->(out:(Turn,Option<T>))
    requires *old(misses)<32 ==> samples@.len()>=budget,
    ensures (out.0==Turn::Park)==(!root && old(q)@.len()==0),
        (out.0==Turn::Root)==root,
        if out.0==Turn::Task {out.1==Some(old(q)@[0])
            && final(q)@==old(q)@.drop_first()}
        else {out.1.is_none() && final(q)@==old(q)@},
{
    let mut left=spin_allowance(budget,*misses);
    let mut i=0usize;
    while left>0
        invariant i+left<=budget, i+left<=samples@.len(), *old(misses)>=32 ==> i+left==0,
        decreases left,
    {
        left=probe_again(left,false,samples[i]);
        i+=1;
    }
    assert(*old(misses)>=32 ==> i==0);
    if budget>0 && recheck(misses,root,!matches!(q.len(),0)) {
        next_turn(root,q)
    } else {
        let out=next_turn(root,q);
        if budget>0 {assert(out.0==Turn::Park);}
        out
    }
}

// A publication cannot slip through the final check. Sending while
// probing needs no OS wake. A later publisher observes the parked mode.
fn publication(early:bool)->(out:(bool,bool))
    ensures out.0==early,out.1==!early,
{
    let mode=if early {OwnerWait::Probing} else {OwnerWait::Parked};
    let (hint,notify)=announce(mode);
    let mut misses=0u16;
    let dispatched=recheck(&mut misses,early,false);
    assert(dispatched==hint);
    (dispatched,notify)
}
}

#[path = "../src/notify_steps.rs"]
mod notify_steps;
use notify_steps::after_release;

verus! {
// A parked owner receives exactly its original notification authority.
// No live signal or waker is needed by the condvar operation.
fn publisher<G,W,O>(guard:G,waker:W,owner:O,mode:OwnerWait)->(out:Option<O>)
    ensures out==if mode==OwnerWait::Parked {Some(owner)}else{None},
{
    let (_,parked)=announce(mode);
    let due=if parked {after_release(guard,Some(owner))} else {None};
    after_release(waker,due)
}
}

verus! {
// A consuming wake keeps the notification capability separate from
// both the publisher's lock guard and the waker it is about to release.
// Neither capability is an input to the eventual notification callback.
fn deliver_once<G,W,O,R,A:FnOnce(O)->R>(
    guard:G,waker:W,owner:O,mode:OwnerWait,notify:A)->(out:Option<R>)
    requires mode==OwnerWait::Parked ==> notify.requires((owner,)),
    ensures out.is_some()==(mode==OwnerWait::Parked),
        if let Some(result)=out {notify.ensures((owner,),result)} else {true},
{
    match publisher(guard,waker,owner,mode) {
        Some(queue)=>Some(notify(queue)),
        None=>None,
    }
}
}
