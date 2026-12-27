include!("remote.rs");
mod withdrawal { include!("shared/withdrawal.rs"); }
use std::collections::VecDeque;
include!("../src/completion_queue.rs");
macro_rules! checked_completion {
    (pub fn publish<K,W>($q:ident:&mut VecDeque<K>,$w:ident:&mut Option<W>,$k:ident:K)->Option<W> $push:block
     pub fn take_ready<K>($r:ident:&mut VecDeque<K>)->Option<K> $take:block
     pub fn select<K,W>($t:ident:&mut VecDeque<K>,$o:ident:&mut Option<W>,$n:ident:W)->(Option<K>,Option<W>) $pop:block) => {
        verus! {
            fn publish<K,W>($q:&mut VecDeque<K>,$w:&mut Option<W>,$k:K)->(out:Option<W>)
                ensures final($q)@==old($q)@.push($k),out==*old($w),final($w).is_none(),
            $push
            fn take_ready<K>($r:&mut VecDeque<K>)->(out:Option<K>)
                ensures if old($r)@.len()==0 {out.is_none() && final($r)@==old($r)@}
                    else {out==Some(old($r)@[0]) && final($r)@==old($r)@.subrange(1,old($r)@.len() as int)},
            $take
            fn select<K,W>($t:&mut VecDeque<K>,$o:&mut Option<W>,$n:W)->(out:(Option<K>,Option<W>))
                ensures if old($t)@.len()==0 {
                    out==(None::<K>,*old($o)) && *final($o)==Some($n) && final($t)@==old($t)@
                } else {
                    out==(Some(old($t)@[0]),Some($n)) && *final($o)==*old($o)
                        && final($t)@==old($t)@.subrange(1,old($t)@.len() as int)
                },
            $pop
        }
    }
}
completion_steps!(checked_completion);
verus! {
// Any finite prefix of older keys. Later announcements join the tail
// and cannot precede the chosen key.
fn service(mut q:VecDeque<u64>,key:u64,later:Vec<u64>)->(out:u64)
    requires !q@.contains(key),later@.len()>=q@.len(),
    ensures out==key,
{
    let mut waiter=None::<u8>;
    let mut rank=q.len();
    let _=publish(&mut q,&mut waiter,key);
    assert(q@[rank as int]==key);
    while rank>0
        invariant rank<=later.len(),rank<q@.len(),q@[rank as int]==key,
        decreases rank,
    {
        let _=take_ready(&mut q);
        rank-=1;
        assert(q@[rank as int]==key);
        let _=publish(&mut q,&mut waiter,later[rank]);
    }
    take_ready(&mut q).unwrap()
}

// A fresh child starts with one probe. If it is pending, only finish
// returns the right to enqueue the second probe. The parent may leave
// before the callback or supply a different waker. No result is lost.
fn two_probes<T>(key:u64, value:T,early:bool,abandon:bool,between:bool)->(out:Option<T>)
    ensures out==Some(value),
{
    let mut q=VecDeque::new();
    let mut waiter=None::<u8>;
    let mut slot=Slot::<T,u64>::Waiting(None);
    let _=publish(&mut q,&mut waiter,key);
    let probe=take_ready(&mut q).unwrap();
    assert(probe==key && q@.len()==0);
    if early {
        let published=finish(&mut slot,value);
        assert(published==Ok::<Option<u64>,T>(None));
    } else {
        let (prev,_)=observe(&mut slot,Some(probe));
        assert(prev==Slot::<T,u64>::Waiting(None));
        let first=take_ready(&mut q);
        assert(first.is_none());
        if !between {
            let registered=select(&mut q,&mut waiter,1);
            assert(registered==(None::<u64>,None::<u8>));
            if abandon {
                let old=withdrawal::claim(&mut waiter);
                assert(old==Some(1u8));
            } else {
                let replaced=select(&mut q,&mut waiter,2);
                assert(replaced==(None::<u64>,Some(1u8)));
            }
        }
        let callback=match finish(&mut slot,value) { Ok(Some(k))=>k, _=>{ assert(false);key } };
        assert(callback==key);
        let parent=publish(&mut q,&mut waiter,callback);
        assert(parent==(if between || abandon {None} else {Some(2u8)}));
        let (key_again,unused)=select(&mut q,&mut waiter,3);
        assert(key_again==Some(key) && unused==Some(3u8));
    }
    assert(q@.len()==0 && waiter.is_none());
    let (ready,_)=observe(&mut slot,None);
    assert(slot==Slot::<T,u64>::Taken);
    let (second,_)=observe(&mut slot,None);
    assert(second==Slot::<T,u64>::Taken);
    match ready {
        Slot::Finished(result)=>Some(result),
        _=>{assert(false);None}
    }
}
}

mod quota {
    include!("budget.rs");
}

verus! {
// A borrowed front keeps its position across cancellation. Finish may
// have captured the old observer before the borrow was dropped.
fn resume_front<T>(q:&mut VecDeque<u64>, value:T, early:bool) -> (out:(u64,Option<T>))
    requires old(q)@.len()>0,
    ensures out==(old(q)@[0],Some(value)),
        final(q)@==old(q)@.subrange(1,old(q)@.len() as int),
{
    let mut slot=Slot::<T,u8>::Waiting(None);
    let (pending, _)=observe(&mut slot,Some(1));
    assert(pending==Slot::<T,u8>::Waiting(None));
    if early {
        let captured=finish(&mut slot,value);
        let retired=unregister(&mut slot);
        assert(captured==Ok::<Option<u8>,T>(Some(1u8)) && retired.is_none());
    } else {
        let retired=unregister(&mut slot);
        assert(retired==Some(1u8));
        let captured=finish(&mut slot,value);
        assert(captured==Ok::<Option<u8>,T>(None));
    }
    let (ready, unused)=observe(&mut slot,Some(2));
    assert(unused==Some(2u8) && slot==Slot::<T,u8>::Taken);
    let result=match ready {
        Slot::Finished(v)=>Some(v),
        _=>{assert(false);None}
    };
    (take_ready(q).unwrap(),result)
}

// Finite FIFO rank, assuming each granted child eventually resolves and
// a yielding parent is served with a positive fresh quota.
fn ordered_drain(mut q:VecDeque<u64>, quota:u32, mut left:u32) -> (out:Vec<u64>)
    requires quota>0, left<=quota,
    ensures out@==q@,
{
    let ghost initial=q@;
    let mut results=Vec::new();
    while q.len()>0
        invariant left<=quota,quota>0,results@+q@==initial,
        decreases q@.len(),if left==0 {1int} else {0int},
    {
        let (remaining,park)=quota::charge(left);
        if park {
            left=quota;
        } else {
            left=remaining;
            let ghost prior=q@;
            let (id,_)=resume_front(&mut q,(),left==0);
            assert(seq![id]+q@ =~= prior);
            results.push(id);
            assert(results@+q@ =~= initial);
        }
    }
    assert(results@ =~= initial);
    results
}
}

include!("shared/receipt.rs");

verus! {
fn retire_after_resolution<H,T>(owner:H, value:T, early:bool) -> (out:(Option<H>,Option<T>))
    ensures out==(Some(owner),Some(value)),
{
    let mut handle=Some(owner);
    let mut slot=Slot::<T,u8>::Waiting(None);
    if !early {
        let (pending,_)=observe(&mut slot,Some(1));
        let first=release_receipt(&mut handle,&pending);
        assert(first.is_none() && handle==Some(owner));
    }
    let _=finish(&mut slot,value);
    let (ready,_)=observe(&mut slot,Some(2));
    let returned=release_receipt(&mut handle,&ready);
    assert(handle.is_none() && slot==Slot::<T,u8>::Taken);
    let duplicate=release_receipt(&mut handle,&ready);
    assert(duplicate.is_none());
    match ready {
        Slot::Finished(v)=>(returned,Some(v)),
        _=>{assert(false);(None,None)}
    }
}
}

verus! {
// The registration decision does not consume the receipt. The worker
// can publish under the lock while the observer is cloning a fresh waker.
fn callback_race<T>(value:T, same:bool, during_clone:bool) -> (out:Option<T>)
    ensures out==Some(value),
{
    let mut slot=Slot::<T,u8>::Waiting(Some(1));
    let (keep,clone)=registration_plan(&slot,same);
    if keep {
        let wake=finish(&mut slot,value);
        assert(wake==Ok::<Option<u8>,T>(Some(1u8)) && same);
    } else if during_clone {
        assert(clone);
        let wake=finish(&mut slot,value);
        assert(wake==Ok::<Option<u8>,T>(Some(1u8)));
        let (result,unused)=observe(&mut slot,Some(2));
        assert(unused==Some(2u8) && slot==Slot::<T,u8>::Taken);
        return match result {
            Slot::Finished(v)=>Some(v),
            _=>{assert(false);None}
        };
    } else {
        let (old,unused)=observe(&mut slot,Some(2));
        assert(clone && old==Slot::<T,u8>::Waiting(Some(1u8)) && unused.is_none());
        let wake=finish(&mut slot,value);
        assert(wake==Ok::<Option<u8>,T>(Some(2u8)));
    }
    let (keep_again,clone_again)=registration_plan(&slot,false);
    assert(!keep_again && !clone_again);
    let (ready,_)=observe(&mut slot,None);
    match ready {
        Slot::Finished(v)=>Some(v),
        _=>{assert(false);None}
    }
}
}

use vstd::simple_pptr::PPtr;
verus! {
// Between probes the environment may append any finite burst of later
// keys. None stands for one parent turn. Once the supplied interleaving
// is exhausted, fair service of the parent is assumed.
fn serve_key<K:Copy>(q:&mut VecDeque<K>,key:K,events:Vec<Option<K>>,
                     quota:u32,mut left:u32)->(out:(K,u32))
    requires 0<quota,left<=quota,
    ensures out.0==key, out.1<quota,
{
    let mut waiter=None::<u8>;
    let mut ahead=q.len();
    let _=publish(q,&mut waiter,key);
    let mut event=0usize;
    loop
        invariant ahead<q@.len(),q@[ahead as int]==key,event<=events.len(),
            0<quota,left<=quota,waiter.is_none(),
        decreases ahead,events.len()-event,if left==0 {1int} else {0int},
    {
        if event<events.len() {
            let next=events[event];
            event+=1;
            if let Some(later)=next {
                let parent=publish(q,&mut waiter,later);
                assert(parent.is_none());
                continue;
            }
        }
        let (remaining,park)=quota::charge(left);
        if park {
            left=quota;
            continue;
        }
        left=remaining;
        let old=take_ready(q).unwrap();
        if ahead==0 {return (old,left);}
        ahead-=1;
    }
}

// The first probe either consumes the result immediately or publishes
// one observer. Completion returns that same key only in the latter
// case. The second probe takes the sole physical output permission.
// Earlier probes may leave other ready keys in the queue.
fn completed_member<T,K:Copy>(mut q:VecDeque<K>,key:K,value:T,early:bool,
        first:Vec<Option<K>>,second:Vec<Option<K>>,quota:u32,left:u32)->(out:(K,T))
    requires 0<quota,left<=quota,
    ensures out==(key,value),
{
    let (ptr,Tracked(owned))=PPtr::new(value);
    let mut slot=Slot::<PPtr<T>,K>::Waiting(None);
    let mut handle=Some(key);
    let (initial,remaining)=serve_key(&mut q,key,first,quota,left);
    let selected=if early {
        let done=finish(&mut slot,ptr);
        assert(done==Ok::<Option<K>,PPtr<T>>(None));
        initial
    } else {
        let (pending,_)=observe(&mut slot,Some(initial));
        let retained=release_receipt(&mut handle,&pending);
        assert(retained.is_none() && handle==Some(key));
        let callback=match finish(&mut slot,ptr) {
            Ok(Some(v))=>v,
            _=>{assert(false);key}
        };
        assert(callback==key);
        serve_key(&mut q,callback,second,quota,remaining).0
    };
    let (done,_)=observe(&mut slot,None);
    let retired=release_receipt(&mut handle,&done).unwrap();
    assert(retired==selected && handle.is_none() && slot==Slot::<PPtr<T>,K>::Taken);
    let output=match done {Slot::Finished(p)=>p,_=>{assert(false);ptr}};
    (retired,output.into_inner(Tracked(owned)))
}
}

verus! {
// Local Task::detach and Task::drop share withdrawal. Completing first
// hands out the callback before withdrawal collects the abandoned result.
// Withdrawing first instead takes the callback and rejects publication.
// Sender::drop attempts cancellation even after successful completion.
fn abandoned_local<T,W>(value:T,observer:W,early:bool)->(out:(T,W,bool))
    ensures out==(value,observer,!early),
{
    let (p,Tracked(saved))=PPtr::new(value);
    let (w,Tracked(registered))=PPtr::new(observer);
    let mut slot=Slot::<Option<PPtr<T>>,PPtr<W>>::Waiting(None);
    let (keep,register)=registration_plan(&slot,false);
    assert(!keep && register);
    let (prior,unused)=observe(&mut slot,Some(w));
    assert(prior==Slot::<Option<PPtr<T>>,PPtr<W>>::Waiting(None) && unused.is_none());
    let (output,callback,wake)=if early {
        let removed=withdraw(&mut slot);
        let callback=match removed {Slot::Waiting(Some(k))=>k,_=>{assert(false);w}};
        let result=finish(&mut slot,Some(p));
        let rejected=match result {Err(Some(k))=>k,_=>{assert(false);p}};
        (rejected,callback,false)
    } else {
        let result=finish(&mut slot,Some(p));
        let callback=match result {Ok(Some(k))=>k,_=>{assert(false);w}};
        let removed=withdraw(&mut slot);
        let abandoned=match removed {Slot::Finished(Some(k))=>k,_=>{assert(false);p}};
        (abandoned,callback,true)
    };
    let repeated=finish(&mut slot,None);
    assert(repeated==Err::<Option<PPtr<W>>,Option<PPtr<T>>>(None));
    assert(slot==Slot::<Option<PPtr<T>>,PPtr<W>>::Taken);
    (output.into_inner(Tracked(saved)),callback.into_inner(Tracked(registered)),wake)
}
}

verus! {
// The worker route is still unarmed when a stolen submission is held in
// a notification. Model both a retained joiner and handle withdrawal.
fn unstarted_abort<H,W,R>(receipt:H,parent:W,cancelled:R,abandoned:bool)->(out:(H,W,R,bool))
    ensures out==(receipt,parent,cancelled,!abandoned),
{
    let (handle,Tracked(owner))=PPtr::new(receipt);
    let (waker,Tracked(callback))=PPtr::new(parent);
    let (result,Tracked(payload))=PPtr::new(cancelled);
    let mut worker=Some(None::<u8>);
    let mut slot=Slot::<PPtr<R>,PPtr<W>>::Waiting(None);
    let mut held=Some(handle);
    let (waiting,unused)=observe(&mut slot,Some(waker));
    let old=release_receipt(&mut held,&waiting);
    assert(unused.is_none() && old.is_none() && held==Some(handle));
    if !cfg!(skip_unstarted_abort_control) {
        let prior=disarm(&mut worker);
        assert(prior.is_none());
    }
    let begin=worker_plan(&worker,false);
    assert(begin==Some(false));
    let (retired,observer,value,delivered)=if abandoned {
        let (route,taken)=withdraw_pair(&mut worker,&mut slot);
        assert(route.is_none());
        let Slot::Waiting(Some(observer))=taken else {assert(false);unreachable!()};
        let (stale,rejected)=resolve_pair(&mut worker,&mut slot,result);
        assert(stale.is_none());
        let Err(value)=rejected else {assert(false);unreachable!()};
        (held.take().unwrap(),observer,value,false)
    } else {
        let (route,wake)=resolve_pair(&mut worker,&mut slot,result);
        assert(route.is_none());
        let Ok(Some(observer))=wake else {assert(false);unreachable!()};
        let (ready,unused)=observe(&mut slot,None);
        assert(unused.is_none());
        let returned=release_receipt(&mut held,&ready).unwrap();
        let Slot::Finished(value)=ready else {assert(false);unreachable!()};
        (returned,observer,value,true)
    };
    assert(held.is_none() && slot==Slot::<PPtr<R>,PPtr<W>>::Taken);
    let stale=disarm(&mut worker);
    assert(stale.is_none());
    (retired.into_inner(Tracked(owner)),observer.into_inner(Tracked(callback)),
        value.into_inner(Tracked(payload)),delivered)
}
}

verus! {
// Dropping an outstanding parent wait races completion publication.
// The winner owns the registration. Both orders preserve the queued key
// and a subsequent poll receives its own unused observer.
fn parent_drop_race<K,W>(key:K,original:W,next:W,early:bool)->(out:(K,W,W))
    ensures out==(key,original,next),
{
    let mut queue=VecDeque::new();
    let mut waiter=None;
    let initial=select(&mut queue,&mut waiter,original);
    assert(initial.0.is_none() && initial.1.is_none());
    let before=if early {withdrawal::claim(&mut waiter)} else {None};
    let sent=publish(&mut queue,&mut waiter,key);
    let after=if early {None} else {withdrawal::claim(&mut waiter)};
    assert(after.is_none() && waiter.is_none());
    let prior=if early {assert(sent.is_none());before.unwrap()} else {sent.unwrap()};
    let (ready,unused)=select(&mut queue,&mut waiter,next);
    assert(queue@.len()==0 && waiter.is_none());
    (ready.unwrap(),prior,unused.unwrap())
}
}
