// The linear PPtr tracks payload identity until retirement. It represents
// the worker permission, not the Arc allocation held by other handles.
include!("../../verus-async/proofs/remote.rs");
include!("../../verus-async/proofs/shared/receipt.rs");
use vstd::simple_pptr::PPtr;
use vstd::atomic::{PAtomicU8,PermissionU8};
#[allow(unused_macros)]
mod lease_mask {
use vstd::prelude::*;
include!("../../verus-memory/src/box_steps.rs");
macro_rules! lease_bit {
    (fn released($i:ident:u8) -> u8 $bit:block $select:item) => {
        verus! {
            pub fn released($i:u8) -> (out:u8)
                requires $i < 7,
                ensures out == 1u8 << $i,
            $bit
        }
    }
}
box_steps!(lease_bit);
}
use lease_mask::released;
mod dispatch { include!("worker_history.rs"); }
include!("../src/runtime/reply/inline_steps.rs");
macro_rules! checked_inline {
    (fn settle_inline<C,R>($c:ident:&mut Option<C>, $o:ident:Option<R>) -> Option<(C,R)> $b:block) => {
        verus! {
            fn settle_inline<C,R>($c:&mut Option<C>, $o:Option<R>) -> (out:Option<(C,R)>)
                requires old($c).is_some(),
                ensures match $o {
                    Some(value) => out == Some((old($c).unwrap(),value)) && final($c).is_none(),
                    None => out.is_none() && *final($c) == *old($c),
                },
            $b
        }
    }
}
inline_steps!(checked_inline);
include!("../src/runtime/cleanup_steps.rs");
macro_rules! checked_cleanup {
    (fn after_cleanup<T>($r:ident:T, $f:ident:T, $c:ident:bool) -> (T,Option<T>) $b:block) => {
        verus! {
            fn after_cleanup<T>($r:T, $f:T, $c:bool) -> (out:(T,Option<T>))
                ensures out == (if $c { ($r,None) } else { ($f,Some($r)) }),
            $b
        }
    }
}
cleanup_steps!(checked_cleanup);
verus! {
pub fn discard_unstarted<T>(id:u64, value:T, abandoned:bool, target:&PAtomicU8, Tracked(lease):Tracked<&mut PermissionU8>, index:u8)
    -> (out:(u64,Option<T>,Option<T>))
    requires index < 7, old(lease).id()==target.id(),
    ensures final(lease).id()==target.id(),
        final(lease).value()==old(lease).value() | (1u8 << index),
        out==(id,None,None),
{
    let (marker,Tracked(perm))=PPtr::new(id);
    let mut credit=Some(marker);
    let mut worker=Some(None::<u8>);
    let mut slot=Slot::<Option<T>,u8>::Waiting(None);
    let (retiring,result)=settle_inline(&mut credit,Some(None::<T>)).unwrap();
    let retired=retiring.into_inner(Tracked(perm));
    let _=target.fetch_or(Tracked(lease),released(index));
    let _=disarm(&mut worker);
    let done=finish(&mut slot,result);
    assert(done.is_ok() && slot==Slot::<Option<T>,u8>::Finished(None));
    let mut receipt=Some(id);
    if abandoned {
        let rescan=disarm(&mut worker);
        assert(rescan.is_none());
        let previous=withdraw(&mut slot);
        assert(previous==Slot::<Option<T>,u8>::Finished(None));
        assert(slot==Slot::<Option<T>,u8>::Taken);
        return (receipt.take().unwrap(),None,None);
    }
    let (previous,_)=observe(&mut slot,None);
    let released=release_receipt(&mut receipt,&previous).unwrap();
    assert(released==retired && receipt.is_none() && slot==Slot::<Option<T>,u8>::Taken);
    (released,None,None)
}

fn prepare(worker:&mut Option<Option<u8>>,byte:u8)->(run:bool)
    ensures run==old(worker).is_some(),
        *final(worker)==if run {Some(Some(byte))} else {None},
{
    let same=matches!(*worker,Some(Some(w)) if w==byte);
    match worker_plan(worker,same) {
        Some(active)=>active,
        None=>arm(worker,byte).0,
    }
}

pub fn settle_after_pending<T>(id:u64, polls:usize, value:T, cancelled:bool, abandoned:bool, debt:bool, clean:bool, prior:bool,
    lane:usize, byte:u8, shards:usize, mut cursor:usize,
    target:&PAtomicU8, Tracked(lease):Tracked<&mut PermissionU8>, index:u8)
    -> (out:(u64,Option<T>,Option<T>))
    requires index < 7, old(lease).id()==target.id(),
        lane<shards, cursor<shards, byte<7, lane as int*7+byte<=usize::MAX,
    ensures final(lease).id()==target.id(),
        final(lease).value()==old(lease).value() | (1u8 << index),
        out.0 == id,
        out.1 == (if cancelled || abandoned || !clean {None} else {Some(value)}),
        out.2 == (if !cancelled && (abandoned || !clean) {Some(value)} else {None}),
{
    let (p, Tracked(perm)) = PPtr::new(id);
    let mut credit = Some(p);
    let mut worker = Some(None::<u8>);
    let (gate,Tracked(mut signal))=PAtomicU8::new(0);
    let mut q=[0u8,1,2,3,4,5,6,6];
    q[byte as usize]=6;
    proof {
        assert forall |i:int| 0<=i<6 implies #[trigger] q[i]!=byte by {
            if i!=byte { assert(q[i]==i); }
        }
    }
    let (fifo,Tracked(mut tickets))=vstd::atomic::PAtomicU64::new(vstd::bytes::u64_from_le_bytes(&q));
    let mut i=0usize;
    while i < polls
        invariant
            tickets.id()==fifo.id(),tickets.value()==dispatch::packet(q),
            i <= polls,worker==(if i==0 {Some(None::<u8>)} else {Some(Some(byte))}),credit == Some(p),
            signal.id()==gate.id(), signal.value()==0, dispatch::backlog(q,byte), cursor<shards, lane<shards,
            perm.pptr() == p, perm.is_init(), perm.value() == id,
        decreases polls-i,
    {
        q=dispatch::service(&gate,Tracked(&mut signal),&fifo,Tracked(&mut tickets),q,lane,byte,shards,&mut cursor,false);
        let run = prepare(&mut worker, byte);
        assert(run);
        let marker = p.borrow(Tracked(&perm));
        assert(*marker == id);
        let pending = settle_inline(&mut credit,None::<Option<T>>);
        assert(pending.is_none());
        i+=1;
    }
    let mut slot = Slot::<Option<T>,u8>::Waiting(None);
    // A pending poll leaves an armed worker. Cancellation transfers
    // this exact wake to the caller. Before the first poll no waker
    // exists, so admission itself must provide service.
    let captured=if cancelled {disarm(&mut worker)} else {None};
    let armed=cancelled && polls>0;
    assert(captured==if armed {Some(byte)} else {None});
    let delayed=armed && prior && debt;
    if let Some(tag)=captured {
        assert(tag==byte);
        if prior {
            let published=dispatch::notify(&gate,Tracked(&mut signal));
            assert(published);
        }
        if !delayed {
            let winner=dispatch::notify(&gate,Tracked(&mut signal));
            assert(winner==!prior);
        }
        let again=disarm(&mut worker);
        assert(again.is_none());
    }
    q=dispatch::service(&gate,Tracked(&mut signal),&fifo,Tracked(&mut tickets),q,lane,byte,shards,&mut cursor,armed);
    let run = prepare(&mut worker, byte);
    let mut receipt=Some(id);
    let mut returned=None;
    if abandoned {
        returned=receipt.take();
        let _ = disarm(&mut worker);
        let _ = withdraw(&mut slot);
    }
    if delayed {
        // Another notification caused the dequeue. The selected
        // cancellation callback only now takes the fresh gate claim.
        let tag=captured.unwrap();
        assert(tag==byte && !run);
        let winner=dispatch::notify(&gate,Tracked(&mut signal));
        assert(winner);
    } else {
        dispatch::claim_during_poll(&gate,Tracked(&mut signal),debt);
    }
    let outcome = if run {Some(value)} else {None};
    let (retiring, result) = settle_inline(&mut credit,Some(outcome)).unwrap();
    assert(credit.is_none());
    let retired = retiring.into_inner(Tracked(perm));
    let _=target.fetch_or(Tracked(lease),released(index));
    let _ = disarm(&mut worker);
    let (result,rejected)=after_cleanup(result,None,clean);
    let published=finish(&mut slot,result);
    let mut free=Vec::new();
    let _=dispatch::retire(&gate,Tracked(&mut signal),&fifo,Tracked(&mut tickets),q,lane,byte,shards,&mut cursor,debt,&mut free);
    assert(signal.value()==3 && free@==seq![(lane as int*7+byte) as usize]);
    let discarded=if clean {None} else {rejected.unwrap()};
    if abandoned {
        assert(slot == Slot::<Option<T>,u8>::Taken);
        let released=returned.unwrap();
        assert(released==retired && receipt.is_none());
        (released,None,if clean {published.unwrap_err()} else {discarded})
    } else {
        assert(published.is_ok());
        let (previous,_)=observe(&mut slot,None);
        let released=release_receipt(&mut receipt,&previous).unwrap();
        assert(released==retired && receipt.is_none() && slot==Slot::<Option<T>,u8>::Taken);
        match previous {
            Slot::Finished(v) => (released,v,discarded),
            _ => {assert(false); (retired,None,None)}
        }
    }
}
}

verus! {
// The local output adapter preserves the sender on failed pinned cleanup.
// Its destructor publishes cancellation. Successful cleanup instead moves
// sender and value together to the completion callback.
fn local_output<T,S>(value:T, sender:S, clean:bool) -> (out:(T,S,bool))
    ensures out==(value,sender,clean),
{
    let (p,Tracked(v))=PPtr::new(value);
    let (s,Tracked(w))=PPtr::new(sender);
    let mut pending=Some(s);
    let (deliver,rejected)=after_cleanup(Some(p),None,clean);
    let action=settle_inline(&mut pending,deliver);
    let (payload,route,sent)=if clean {
        assert(pending.is_none() && rejected.is_none());
        let (sender,value)=action.unwrap();
        (value,sender,true)
    } else {
        assert(action.is_none());
        (rejected.unwrap().unwrap(),pending.take().unwrap(),false)
    };
    assert(pending.is_none());
    (payload.into_inner(Tracked(v)),route.into_inner(Tracked(w)),sent)
}
}

verus! {
// will_wake need only be sound on positive answers. A false negative
// replaces the registration and returns the previous owned reference.
fn replace_route(previous:u64,next:u64,same:bool,early:bool)->(out:Option<u64>)
    requires same ==> previous==next,
    ensures out==if early {None} else {Some(next)},
{
    let mut worker=Some(Some(previous));
    if early {
        let captured=disarm(&mut worker);
        assert(captured==Some(previous));
    }
    let run=match worker_plan(&worker,same) {
        Some(active)=>active,
        None=>{
            let (active,retired)=arm(&mut worker,next);
            assert(retired==Some(previous));
            active
        }
    };
    assert(run==!early);
    let target=disarm(&mut worker);
    let repeated=disarm(&mut worker);
    assert(repeated.is_none());
    target
}
}
