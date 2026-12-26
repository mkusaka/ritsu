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
include!("shared/inline_steps.rs");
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
    let (retiring,result)=terminal_inline(&mut credit,None::<T>,false);
    let retired=retiring.into_inner(Tracked(perm));
    let _=target.fetch_or(Tracked(lease),released(index));
    let (_,done)=resolve_pair(&mut worker,&mut slot,result);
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
        let pending = settle_poll(&mut credit,Some(Ok(Poll::<T>::Pending)),());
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
        let _ = withdraw_pair(&mut worker,&mut slot);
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
    let (retiring, result) = terminal_inline(&mut credit,outcome,run);
    assert(credit.is_none());
    let retired = retiring.into_inner(Tracked(perm));
    let _=target.fetch_or(Tracked(lease),released(index));
    let (result,rejected)=after_cleanup(result,None,clean);
    let (_,published)=resolve_pair(&mut worker,&mut slot,result);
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

macro_rules! check_reclaim {
    (fn never_started<W>($w:ident:&Option<Option<W>>)->bool $check:block
     fn reclaim_body<T>($fresh:ident:bool,$body:ident:&mut Option<T>)->Option<T> $take:block) => {
        verus! {
            fn never_started<W>($w:&Option<Option<W>>)->(out:bool)
                ensures out==(*$w==Some(None)),
            $check
            fn reclaim_body<T>($fresh:bool,$body:&mut Option<T>)->(out:Option<T>)
                ensures if $fresh {out==*old($body) && final($body).is_none()}
                    else {out.is_none() && *final($body)==*old($body)},
            $take
        }
    };
}
reclaim_steps!(check_reclaim);

verus! {
// Exclusive Runner ownership excludes a racing first poll. Closing the
// observer can only remove an existing registration, never reopen it.
fn rejected_body<T>(value:T,attempts:usize,closed:bool,late_cancel:bool)
    -> (out:(Option<T>,Option<T>))
    ensures if attempts==0 && !closed {out==(Some(value),None)}
        else {out==(None,Some(value))},
{
    let mut worker=Some(None::<u8>);
    let mut count=0usize;
    let mut body=Some(value);
    while count<attempts
        invariant count<=attempts,
            worker==if count==0 {Some(None)} else {Some(Some(7u8))},
        decreases attempts-count,
    {
        let started=prepare(&mut worker,7);
        assert(started);
        count+=1;
    }
    if closed {let _=disarm(&mut worker);}
    let fresh=never_started(&worker);
    if late_cancel {let _=disarm(&mut worker);}
    let returned=reclaim_body(fresh,&mut body);
    (returned,body)
}
}
