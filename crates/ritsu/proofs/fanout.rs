include!("versioned.rs");
use std::collections::VecDeque;
use vstd::simple_pptr::PPtr;
include!("../src/channel/fanout_steps.rs");

macro_rules! client {
    ($view:item
     fn locate($r:ident:u64,$n:ident:usize,$c:ident:bool,$s:ident:&mut u64)->Position $locate:block
     fn append<T>($q:ident:&mut VecDeque<T>,$l:ident:usize,$v:ident:T)->Option<T> $append:block) => {
        verus! {
            $view

            fn locate($r:u64,$n:usize,$c:bool,$s:&mut u64)->(out:Position)
                requires $n<=$r,*old($s)<=$r,
                ensures *old($s)<=*final($s)<=$r,
                    *old($s)<$r-$n ==> out==Position::Lagged(($r-$n-*old($s)) as u64)
                        && *final($s)==$r-$n,
                    $r-$n<=*old($s)<$r ==> *final($s)==*old($s)+1
                        && out==Position::Index((*old($s)-($r-$n)) as usize),
                    *old($s)==$r ==> out==(if $c {Position::Closed} else {Position::Wait}),
                    match out {
                        Position::Index(index)=>index<$n,
                        Position::Lagged(lost)=>lost>0 && *final($s)==*old($s)+lost,
                        _=>*final($s)==*old($s),
                    },
            $locate

            fn append<T>($q:&mut VecDeque<T>,$l:usize,$v:T)->(out:Option<T>)
                requires 0<$l,old($q)@.len()<=$l,
                ensures 1<=final($q)@.len()<=$l,
                    if old($q)@.len()==$l {
                        out==Some(old($q)@[0])
                        && final($q)@==old($q)@.subrange(1,old($q)@.len() as int).push($v)
                    } else {out.is_none() && final($q)@==old($q)@.push($v)},
            $append
        }
    }
}
fanout_steps!(client);

verus! {
// Recheck after reporting lag reads the oldest retained item. Closing
// does not skip data. A caught-up cursor remains stationary.
fn lag_to_first(revision:u64,retained:usize,mut seen:u64,closed:bool)
    requires 0<retained<=revision,seen<revision-retained,
{
    let missed=locate(revision,retained,closed,&mut seen);
    assert(matches!(missed,Position::Lagged(_)));
    let first=locate(revision,retained,closed,&mut seen);
    assert(first==Position::Index(0));
}

// One retained payload is replaced only after publication succeeds.
// The evicted ownership right and the new right are independently
// reclaimable. A watch cursor can drain the new revision after closure.
fn replacement<T>(old:T,current:T)->(out:(T,T))
    ensures out==(old,current),
{
    let (a,Tracked(first))=PPtr::new(old);
    let (b,Tracked(second))=PPtr::new(current);
    let mut history=VecDeque::<PPtr<T>>::new();
    let prior=append(&mut history,1,a);
    assert(prior.is_none());
    let mut seen=1u64;
    let (revision,_,accepted)=advance(seen,false);
    assert(accepted);
    let retired=append(&mut history,1,b).unwrap();
    let latest=observe(revision,true,&mut seen);
    assert(latest==Some(Some(2u64)));
    let again=observe(revision,true,&mut seen);
    assert(again==Some(None::<u64>));
    let snapshot=history.pop_back().unwrap();
    assert(history@.len()==0);
    (retired.into_inner(Tracked(first)),snapshot.into_inner(Tracked(second)))
}
}

verus! {
// A send rejected after close or with no receivers returns the caller's
// value. Acceptance preserves the bounded suffix and seals on exhaustion.
fn publication<T>(q:&mut VecDeque<T>,limit:usize,revision:&mut u64,closed:&mut bool,
    receivers:usize,value:T)->(out:Result<Option<T>,T>)
    requires 0<limit,old(q)@.len()<=limit,old(q)@.len()<=*old(revision),
        *old(revision)==u64::MAX ==> *old(closed),
    ensures final(q)@.len()<=limit,final(q)@.len()<=*final(revision),
        *final(revision)==u64::MAX ==> *final(closed),
        out.is_ok()==(!*old(closed) && receivers>0),
        out.is_err() ==> out==Err::<Option<T>,_>(value) && *final(revision)==*old(revision)
            && final(q)@==old(q)@,
        out.is_ok() ==> *final(revision)==*old(revision)+1
            && final(q)@.len()>0 && final(q)@[final(q)@.len()-1]==value
            && matches!(out,Ok(Some(_)))==(old(q)@.len()==limit),
{
    let (next,sealed,accepted)=advance(*revision,*closed);
    if !accepted || receivers==0 { return Err(value); }
    let retired=append(q,limit,value);
    *revision=next;
    *closed=sealed;
    Ok(retired)
}
}
