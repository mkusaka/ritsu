// The relaxed flag only shortens a bounded probe. The owner re-enters
// the mutex before dispatch or sleep, even if every observation is stale.
include!("channel_hint.rs");
include!("../src/root_probe.rs");
#[path = "../src/turn.rs"]
mod turn;
pub(crate) use turn::{choose, Turn};
include!("../../verus-async/src/machine.rs");
define_machine!(verus, [open spec]);
#[path = "../src/dispatch_steps.rs"]
mod dispatch_steps;
pub(crate) use dispatch_steps::{enqueue_task, finish_pending, next_turn, release_index, take_job};
use std::collections::VecDeque;

macro_rules! checked_probe {
    ($mode:item fn announce($m:ident:OwnerWait)->(bool,bool) $announce:block
     fn spin_allowance($b:ident:u16,$n:ident:u16)->u16 $allow:block
     fn recheck($k:ident:&mut u16,$r:ident:bool,$q:ident:bool)->bool $check:block) => {
        verus! {
            $mode
            fn announce($m:OwnerWait)->(out:(bool,bool))
                ensures out.0==($m==OwnerWait::Probing),out.1==($m==OwnerWait::Parked),
            $announce
            fn spin_allowance($b:u16,$n:u16)->(out:u16)
                ensures out<=$b,$n>=32 ==> out==0,
            $allow
            fn recheck($k:&mut u16,$r:bool,$q:bool)->(ok:bool)
                ensures ok==($r || $q),ok ==> *final($k)==0,*final($k)<16384,
                    !ok && *old($k)<16383 ==> *final($k)==*old($k)+1,
            $check
        }
    }
}
root_probe!(checked_probe);

verus! {
// The root and task queue here are the real mutex-protected observations
// after the spin. There is no relation to the advisory sample sequence.
fn after_probe<T>(budget:u16,misses:&mut u16,samples:&Vec<bool>,root:bool,q:&mut VecDeque<T>)
    ->(out:(Turn,Option<T>))
    requires samples@.len()>=budget,
    ensures (out.0==Turn::Park)==(!root && old(q)@.len()==0),
        (out.0==Turn::Root)==root,
        if out.0==Turn::Task {out.1==Some(old(q)@[0])
            && final(q)@==old(q)@.drop_first()}
        else {out.1.is_none() && final(q)@==old(q)@},
{
    let mut left=spin_allowance(budget,*misses);
    let mut i=0usize;
    while left>0
        invariant samples@.len()>=budget,i+left<=budget,
        decreases left,
    {
        left=probe_again(left,false,samples[i]);
        i+=1;
    }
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

include!("../src/notify_steps.rs");
macro_rules! verify_release {
    (pub(crate) fn after_release<T,O>($r:ident:T,$o:ident:Option<O>)->Option<O> $body:block) => {
        verus! {
            fn after_release<T,O>($r:T,$o:Option<O>)->(out:Option<O>)
                ensures out==$o,
            $body
        }
    };
}
notify_steps!(verify_release);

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
