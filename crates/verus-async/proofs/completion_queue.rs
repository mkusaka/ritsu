include!("rights.rs");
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
                let old=waiter.take();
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

include!("../src/receipt.rs");
macro_rules! checked_receipt {
    (pub fn registration_plan<R,W>($x:ident:&Slot<R,W>, $same:ident:bool) -> (bool,bool) $plan:block
     pub fn release_receipt<H,R,W>($h:ident:&mut Option<H>, $s:ident:&Slot<R,W>) -> Option<H> $b:block) => {
        verus! {
            fn registration_plan<R,W>($x:&Slot<R,W>, $same:bool) -> (out:(bool,bool))
                ensures match *$x {
                    Slot::Waiting(Some(_)) => out==($same,!$same),
                    Slot::Waiting(None) => out==(false,true),
                    _ => out==(false,false),
                },
            $plan
            fn release_receipt<H,R,W>($h:&mut Option<H>, $s:&Slot<R,W>) -> (out:Option<H>)
                ensures match *$s {
                    Slot::Waiting(_) => out.is_none() && *final($h)==*old($h),
                    _ => out==*old($h) && final($h).is_none(),
                },
            $b
        }
    }
}
receipt_steps!(checked_receipt);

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
