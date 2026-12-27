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
     #[allow(clippy::len_zero)]
     fn release_prefix<T>($h:ident:&mut VecDeque<(T,usize)>,$w:ident:&mut usize)->Vec<T> {
         let mut $vout:ident=Vec::new();
         while *$head:ident==0 && $list:ident.len()>0 $step:block
         $result:ident
     }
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

            fn release_prefix<T>($h:&mut VecDeque<(T,usize)>,$w:&mut usize)->(out:Vec<T>)
                ensures
                    out@.len()+final($h)@.len()==old($h)@.len(),
                    final($h)@==old($h)@.skip(out@.len() as int),
                    *final($w)==boundary(old($h)@,*old($w),out@.len() as int),
                    *final($w)>0 || final($h)@.len()==0,
                    forall|i:int| #![trigger out@[i]] 0<=i<out@.len() ==>
                        out@[i]==old($h)@[i].0 && boundary(old($h)@,*old($w),i)==0,
            {
                let mut $vout=Vec::<T>::new();
                assert($h@ =~= old($h)@.skip(0));
                while *$head==0 && $list.len()>0
                    invariant
                        $vout@.len()+$h@.len()==old($h)@.len(),
                        $h@==old($h)@.skip($vout@.len() as int),
                        *$w==boundary(old($h)@,*old($w),$vout@.len() as int),
                        forall|i:int| #![trigger $vout@[i]] 0<=i<$vout@.len() ==>
                            $vout@[i]==old($h)@[i].0 && boundary(old($h)@,*old($w),i)==0,
                    decreases $h@.len(),
                {
                    let ghost before=$vout@;
                    assert($h@[0]==old($h)@[before.len() as int]);
                    $step;
                    proof {
                        assert($h@ =~= old($h)@.skip($vout@.len() as int));
                        assert forall|i:int| #![trigger $vout@[i]] 0<=i<$vout@.len() implies
                            $vout@[i]==old($h)@[i].0 && boundary(old($h)@,*old($w),i)==0 by {
                            if i<before.len() { assert(before[i]==$vout@[i]); }
                        }
                    }
                }
                $result
            }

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
spec fn boundary<T>(history:Seq<(T,usize)>,first:usize,i:int)->usize {
    if i==0 {first} else {history[i-1].1}
}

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

// A sequence is a ghost enumeration of the live endpoints. Its order
// is irrelevant. A caller may expose the cursor being used at the end.
verus! {
spec fn valid_cursors(revision:u64,cursors:Seq<u64>)->bool {
    forall|i:int| 0<=i<cursors.len() ==> #[trigger] cursors[i]<=revision
}
spec fn units(test:bool)->nat { if test {1nat} else {0nat} }
spec fn readers_at(revision:u64,size:usize,cursors:Seq<u64>,index:int)->nat
    decreases cursors.len(),
{
    if cursors.len()==0 {0nat}
    else {
        readers_at(revision,size,cursors.drop_last(),index)
        + units(bucket(revision,size,cursors.last())==index)
    }
}

proof fn add_cursor(r:u64,n:usize,c:Seq<u64>,seen:u64,i:int)
    ensures readers_at(r,n,c.push(seen),i)==readers_at(r,n,c,i)+units(bucket(r,n,seen)==i),
{
    assert(c.push(seen).drop_last() =~= c);
    assert(c.push(seen).last()==seen);
}

proof fn split_cursor(r:u64,n:usize,c:Seq<u64>)
    requires c.len()>0,valid_cursors(r,c),
    ensures valid_cursors(r,c.drop_last()), c.last()<=r,
{
    assert forall|i:int|0<=i<c.drop_last().len() implies c.drop_last()[i]<=r by {
        assert(c.drop_last()[i]==c[i]);
    }
    assert(c.last()==c[c.len()-1]);
}

proof fn reader_bounds(r:u64,n:usize,c:Seq<u64>,i:int)
    requires n<=r,valid_cursors(r,c),
    ensures readers_at(r,n,c,i)<=c.len(),
        i>n ==> readers_at(r,n,c,i)==0,
    decreases c.len(),
{
    if c.len()>0 {
        split_cursor(r,n,c);
        reader_bounds(r,n,c.drop_last(),i);
    }
}

// No receiver scan on send. The outgoing count folds into the front
// only on eviction. Every later boundary stays attached to its value.
proof fn publish_counts(r:u64,n:usize,limit:usize,c:Seq<u64>,i:int)
    requires n<=r<u64::MAX,0<limit,n<=limit,valid_cursors(r,c),i>=0,
    ensures readers_at((r+1) as u64,if n==limit {n}else{(n+1) as usize},c,i)==
        if n<limit {readers_at(r,n,c,i)}
        else if i==0 {readers_at(r,n,c,0)+readers_at(r,n,c,1)}
        else {readers_at(r,n,c,i+1)},
    decreases c.len(),
{
    if c.len()>0 {
        split_cursor(r,n,c);
        publication_boundary(r,n,limit,c.last());
        publish_counts(r,n,limit,c.drop_last(),i);
    }
}

// Reclaiming the front only changes the coordinate system. This lemma
// applies once per entry drained after withdrawal of a slow reader.
proof fn retire_counts(r:u64,n:usize,c:Seq<u64>,i:int)
    requires 0<n<=r,valid_cursors(r,c),readers_at(r,n,c,0)==0,i>=0,
    ensures readers_at(r,(n-1) as usize,c,i)==readers_at(r,n,c,i+1),
        forall|j:int|0<=j<c.len() ==> #[trigger] c[j]>=r-(n-1),
    decreases c.len(),
{
    if c.len()>0 {
        split_cursor(r,n,c);
        shift_after_release(r,n,c.last());
        retire_counts(r,n,c.drop_last(),i);
        assert forall|j:int|0<=j<c.len() implies c[j]>=r-(n-1) by {
            if j==c.len()-1 {assert(c[j]==c.last());}
            else {assert(c[j]==c.drop_last()[j]);}
        }
    }
}
}

verus! {
// At any given boundary, registration increments the count precisely
// when the cloned cursor or new subscriber is assigned to that boundary.
// Cancellation is its inverse, including a lagged clone at bucket zero.
fn change_membership(count:&mut usize,revision:u64,size:usize,seen:u64,index:usize,
    joining:bool,Ghost(peers):Ghost<Seq<u64>>)
    requires size<=revision,seen<=revision,valid_cursors(revision,peers),peers.len()<usize::MAX,
        *old(count)==readers_at(revision,size,if joining {peers}else{peers.push(seen)},index as int),
    ensures *final(count)==readers_at(revision,size,if joining {peers.push(seen)}else{peers},index as int),
{
    proof {
        reader_bounds(revision,size,peers,index as int);
        add_cursor(revision,size,peers,seen,index as int);
    }
    if frontier(revision,size,seen)==index {
        if joining {add_readers(count,1);}else{leave(count);}
    }
}

// Check the move of a successful reader at every boundary, including
// the final read which makes the first bucket empty.
fn cross_boundary(count:&mut usize,revision:u64,size:usize,seen:&mut u64,index:usize,
    closed:bool,Ghost(peers):Ghost<Seq<u64>>)
    requires size<=revision,*old(seen)<=revision,valid_cursors(revision,peers),peers.len()<usize::MAX,
        *old(count)==readers_at(revision,size,peers.push(*old(seen)),index as int),
    ensures *final(count)==readers_at(revision,size,peers.push(*final(seen)),index as int),
        *final(seen)<=revision,
{
    let before=*seen;
    let pos=locate(revision,size,closed,seen);
    proof {
        reader_bounds(revision,size,peers,index as int);
        add_cursor(revision,size,peers,before,index as int);
        add_cursor(revision,size,peers,*seen,index as int);
    }
    if let Position::Index(i)=pos {
        if i==index {leave(count);}
        if i+1==index {add_readers(count,1);}
    }
}

fn fold_evicted(first:&mut usize,trailing:usize,revision:u64,size:usize,Ghost(c):Ghost<Seq<u64>>)
    requires 0<size<=revision<u64::MAX,valid_cursors(revision,c),c.len()<=usize::MAX,
        *old(first)==readers_at(revision,size,c,0),trailing==readers_at(revision,size,c,1),
    ensures *final(first)==readers_at((revision+1) as u64,size,c,0),
{
    proof {
        publish_counts(revision,size,size,c,0);
        assert(valid_cursors((revision+1) as u64,c));
        reader_bounds((revision+1) as u64,size,c,0);
    }
    add_readers(first,trailing);
}
}

verus! {
// A notified receiver rechecks the quota before observing the next
// snapshot. Under exhaustion even a lag indication remains unread.
fn metered_observation(revision:u64,retained:usize,closed:bool,watch:bool,
    seen:&mut u64,exhausted:bool)->(charge:bool)
    requires retained<=revision,*old(seen)<=revision,
    ensures charge==(!exhausted && (*old(seen)<revision || closed)),
        !charge ==> *final(seen)==*old(seen),
        *old(seen)<=*final(seen)<=revision,
        charge && watch ==> *final(seen)==revision,
        charge && !watch && *old(seen)<revision-retained ==> *final(seen)==revision-retained,
        charge && !watch && revision-retained<=*old(seen)<revision ==> *final(seen)==*old(seen)+1,
{
    if exhausted {return false;}
    if watch {
        observe(revision,closed,seen).is_some()
    } else {
        !matches!(locate(revision,retained,closed,seen),Position::Wait)
    }
}
}
