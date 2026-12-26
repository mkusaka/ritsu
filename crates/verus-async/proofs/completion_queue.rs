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
