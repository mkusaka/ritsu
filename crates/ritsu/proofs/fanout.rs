include!("versioned.rs");
use std::collections::VecDeque;
use vstd::simple_pptr::PPtr;
include!("../src/channel/fanout_steps.rs");

macro_rules! client {
    ($view:item
     fn locate($r:ident:u64,$n:ident:usize,$c:ident:bool,$s:ident:&mut u64)->Position $locate:block
     fn frontier($rev:ident:u64,$size:ident:usize,$cursor:ident:u64)->usize $bucket:block
     fn add_readers($dst:ident:&mut usize,$nread:ident:usize) $add:block
     fn leave($src:ident:&mut usize) $leave:block
     fn release_front<T>($hist:ident:&mut VecDeque<(T,usize)>,$waiting:ident:&mut usize)->Option<T> $release:block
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

            fn frontier($rev:u64,$size:usize,$cursor:u64)->(index:usize)
                requires $size<=$rev, $cursor<=$rev,
                ensures index<=$size, index==bucket($rev,$size,$cursor),
            $bucket

            fn add_readers($dst:&mut usize,$nread:usize)
                requires *old($dst)+$nread<=usize::MAX,
                ensures *final($dst)==*old($dst)+$nread,
            $add

            fn leave($src:&mut usize)
                requires *old($src)>0,
                ensures *final($src)+1==*old($src),
            $leave

            fn release_front<T>($hist:&mut VecDeque<(T,usize)>,$waiting:&mut usize)->(out:Option<T>)
                ensures if *old($waiting)==0 && old($hist)@.len()>0 {
                    out==Some(old($hist)@[0].0) && *final($waiting)==old($hist)@[0].1
                        && final($hist)@==old($hist)@.subrange(1,old($hist)@.len() as int)
                } else {out.is_none() && *final($waiting)==*old($waiting) && final($hist)@==old($hist)@},
            $release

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
verus! {
spec fn bucket(revision:u64,retained:usize,seen:u64)->int {
    if seen<=revision-retained {0} else {seen-(revision-retained)}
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

verus! {
// A lag report does not move the reader count. Only reading a value
// crosses a boundary, and the new boundary is inside the same history.
fn read_boundary(revision:u64,retained:usize,closed:bool,seen:&mut u64)
    requires retained<=revision,*old(seen)<=revision,
    ensures *final(seen)<=revision,
        bucket(revision,retained,*final(seen))==bucket(revision,retained,*old(seen))
           + if revision-retained<=*old(seen)<revision {1int} else {0int},
{
    let before=frontier(revision,retained,*seen);
    match locate(revision,retained,closed,seen) {
        Position::Index(index)=>{
            assert(index==before && index<retained);
            let after=frontier(revision,retained,*seen);assert(after==index+1);
        },
        _=>{let after=frontier(revision,retained,*seen);assert(after==before);}
    }
}

// Every live cursor stays on the same boundary when the queue grows.
// On eviction only the first two counts merge. A lagging cursor remains
// on bucket zero until it reads a retained value.
proof fn publication_boundary(revision:u64,retained:usize,limit:usize,seen:u64)
    requires seen<=revision,retained<=revision< u64::MAX,0<limit,retained<=limit,
    ensures if retained==limit {
        bucket((revision+1) as u64,retained,seen)==
            if bucket(revision,retained,seen)<=1 {0} else {bucket(revision,retained,seen)-1}
    } else {
        bucket((revision+1) as u64,(retained+1) as usize,seen)==bucket(revision,retained,seen)
    },
{}

// All surviving readers have passed an item before a non-evicting
// retirement. Removing it cannot invent lag or change the next revision.
proof fn shift_after_release(revision:u64,retained:usize,seen:u64)
    requires seen<=revision,0<retained<=revision,bucket(revision,retained,seen)>0,
    ensures seen>=revision-(retained-1),
        bucket(revision,(retained-1) as usize,seen)+1==bucket(revision,retained,seen),
{}

// Two readers share a publication. The second can either leave or
// receive. In both cases the last outstanding read retires the sole
// history ownership right without waiting for another publication.
fn last_reader<T>(value:T,second_reads:bool)->(out:T)
    ensures out==value,
{
    let (pointer,Tracked(permission))=PPtr::new(value);
    let mut history=VecDeque::new();
    let mut first=1usize;
    let _=append(&mut history,2,(pointer,0usize));
    add_readers(&mut first,1);
    leave(&mut first);
    let (stored,mut next)=history.pop_front().unwrap();
    add_readers(&mut next,1);
    history.push_back((stored,next));
    let kept=release_front(&mut history,&mut first);
    assert(kept.is_none());
    leave(&mut first);
    if second_reads {
        let (stored,mut next)=history.pop_front().unwrap();
        add_readers(&mut next,1);
        history.push_back((stored,next));
    }
    let retired=release_front(&mut history,&mut first).unwrap();
    assert(history@.len()==0 && first==if second_reads {2usize}else{1usize});
    retired.into_inner(Tracked(permission))
}
}
