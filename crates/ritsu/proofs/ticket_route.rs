// Identity and cyclic traversal for the physical ticket queues.
use vstd::prelude::*;
include!("../src/ticket_route.rs");

macro_rules! checked {
    (fn locate($id:ident: usize) -> (usize, u8) $split:block
     fn restore($i:ident: usize, $b:ident: u8) -> usize $join:block
     fn advance($s:ident: usize, $n:ident: usize) -> usize $inc:block) => {
        verus! {
            pub fn locate($id: usize) -> (out: (usize, u8))
                ensures out.0 as int * 7 + out.1 == $id, out.1 < 7,
            $split

            pub fn restore($i: usize, $b: u8) -> (out: usize)
                requires $i as int * 7 + $b <= usize::MAX,
                ensures out == $i as int * 7 + $b,
            $join

            pub fn advance($s: usize, $n: usize) -> (out: usize)
                requires $s < $n,
                ensures out < $n, out == (if $s + 1 == $n { 0int } else { $s as int + 1 }),
            $inc
        }
    }
}
ticket_route!(checked);

verus! {
fn round_trip(id: usize, capacity: usize, shards: usize) -> (out: usize)
    requires id < capacity, capacity <= shards as int * 7,
    ensures out == id, out < capacity,
{
    let (shard, byte) = locate(id);
    assert(shard < shards);
    restore(shard, byte)
}

pub open spec fn distance(cursor: int, target: int, count: int) -> int {
    if cursor <= target { target - cursor } else { count - cursor + target }
}

// Every non-target visit strictly reduces the number of remaining visits
// before the next examination of the target shard.
fn visit(cursor: usize, target: usize, count: usize) -> (out: usize)
    requires cursor < count, target < count, cursor != target,
    ensures out < count,
        0 <= distance(out as int, target as int, count as int)
        < distance(cursor as int, target as int, count as int) < count,
{
    advance(cursor, count)
}
}
fn main() {}

include!("../src/word_steps.rs");
macro_rules! checked_word {
    (fn slot_region($id:ident:usize)->usize $index:block
     fn word_location($s:ident:usize)->(usize,u8) $body:block) => {
        verus! {
            pub fn slot_region($id:usize)->(out:usize)
                ensures out==$id as int/56,
            $index
            fn word_location($s:usize)->(out:(usize,u8))
                ensures out.0 as int * 8 + out.1 == $s, out.1 < 8,
            $body
        }
    }
}
word_steps!(checked_word);
verus! {
// A signal keeps only the block, word offset and local FIFO byte.
// The owner visits the same word when reconstructing the global slot.
fn block_route(id:usize,capacity:usize,shards:usize,blocks:usize)->(out:(usize,u8,u8))
    requires id<capacity, capacity<=shards as int*7, shards<=blocks as int*8,
    ensures out.0<blocks, out.1<8, out.2<7,
        (out.0 as int*8 + out.1)*7 + out.2 == id,
{
    let (shard,byte)=locate(id);
    let (block,offset)=word_location(shard);
    assert(shard<shards && block<blocks);
    let received=restore(shard,byte);
    assert(received==id);
    (block,offset,byte)
}

fn distinct_slots(left:usize,right:usize,capacity:usize,shards:usize,blocks:usize)
    requires left<capacity,right<capacity,left!=right,
        capacity<=shards as int*7, shards<=blocks as int*8,
{
    let a=block_route(left,capacity,shards,blocks);
    let b=block_route(right,capacity,shards,blocks);
    assert(a!=b);
}
}

verus! {
// Cursor visits are counted even when a hot neighboring word ends a
// try_tick early. The next call resumes with the already advanced cursor.
pub fn reach(mut cursor:usize,target:usize,count:usize)->(out:(usize,usize))
    requires cursor<count,target<count,
    ensures out.0<count,out.0==(if target+1==count {0int} else {target as int+1}),
        1<=out.1<=count,
{
    let mut visits=0usize;
    while cursor!=target
        invariant cursor<count,target<count,
            visits + distance(cursor as int,target as int,count as int)<count,
        decreases distance(cursor as int,target as int,count as int),
    {
        cursor=visit(cursor,target,count);
        visits+=1;
    }
    (advance(cursor,count),visits+1)
}
}

include!("../src/extent_steps.rs");
macro_rules! checked_extent {
    (fn extend($n:ident:usize,$s:ident:usize)->usize $inc:block
     fn sole_slot($free:ident:usize,$cap:ident:usize,$live:ident:bool,$debt:ident:bool)->bool $solo:block
     fn sparse_scan($length:ident:usize,$limit:ident:usize,$space:ident:usize)->bool $sparse:block
     fn scan_extent($h:ident:usize,$f:ident:usize,$c:ident:usize)->usize $scan:block) => {
        verus! {
            fn extend($n:usize,$s:usize)->(out:usize)
                requires $s<usize::MAX,
                ensures out>=$n,out>$s,out==$n || out==$s+1,
            $inc
            fn sole_slot($free:usize,$cap:usize,$live:bool,$debt:bool)->(out:bool)
                ensures out==($free+1==$cap && ($live || $debt)),
            $solo
            fn sparse_scan($length:usize,$limit:usize,$space:usize)->(out:bool)
                requires $space<=$limit,
                ensures out==($length>32 && $limit-$space<$length),
            $sparse
            fn scan_extent($h:usize,$f:usize,$c:usize)->(out:usize)
                ensures out==if $f==$c {0usize} else {$h},
            $scan
        }
    }
}
extent_steps!(checked_extent);
verus! {
// Include every occupied slot, including a job whose last wake still
// owes publication. A slot outside the bound must be completely free.
pub open spec fn covers(occupied:Set<usize>,extent:usize)->bool {
    forall |id:usize| #[trigger] occupied.contains(id) ==> id<extent as int*7
}
pub fn install_extent(extent:usize,id:usize,count:usize,Ghost(before):Ghost<Set<usize>>)->(out:usize)
    requires covers(before,extent),extent<=count,id<count as int*7,
    ensures covers(before.insert(id),out),out>=extent,out<=count,
        id<extent as int*7 ==> out==extent,
{
    let (shard,_)=locate(id);
    let next=extend(extent,shard);
    assert forall |slot:usize| #[trigger] before.insert(id).contains(slot) implies
        slot<next as int*7 by {
        if slot!=id { assert(before.contains(slot)); }
    }
    next
}
fn scan_bound(extent:usize,free:usize,capacity:usize,Ghost(live):Ghost<Set<usize>>,
    Ghost(stale):Ghost<Set<usize>>)->(out:usize)
    requires covers(live.union(stale),extent),free+live.len()+stale.len()==capacity,
    ensures covers(live.union(stale),out),stale.len()>0 ==> out==extent,
        out==0 ==> live.is_empty() && stale.is_empty(),
{
    if extent==0 {
        assert(live.union(stale) =~= Set::<usize>::empty());
        assert(live =~= Set::<usize>::empty());
        assert(stale =~= Set::<usize>::empty());
    }
    scan_extent(extent,free,capacity)
}
// Growth may change the wrap point on every tick. Use the allocated
// capacity as a fixed upper bound on distance to the selected shard.
fn visit_with_growth(cursor:usize,target:usize,extent:usize,count:usize)->(out:usize)
    requires cursor<extent,target<extent,extent<=count,cursor!=target,
    ensures out<extent,distance(out as int,target as int,count as int)
        <distance(cursor as int,target as int,count as int),
{
    advance(cursor,extent)
}
}

verus! {
// A prior selection is only a hint. Membership of the current occupant
// must be checked again after reuse. Include unpaid publication debt.
pub fn singleton_route(free:usize,capacity:usize,last:usize,live:bool,draining:bool,
        count:usize,cursor:usize,Ghost(used):Ghost<Set<usize>>)->(out:Option<(usize,usize)>)
    requires free+used.len()==capacity,
        (live || draining)==used.contains(last),covers(used,count),cursor<count,
    ensures out.is_some()==(free+1==capacity && (live || draining)), out.is_some() ==> {
        &&& out.unwrap().0<count && out.unwrap().1<count
        &&& forall |id:usize| #[trigger] used.contains(id) ==> id==last
            && out.unwrap().0 as int*7<=id<out.unwrap().0 as int*7+7
    },
{
    if sole_slot(free,capacity,live,draining) {
        assert(used.contains(last));
        assert(used.remove(last).len()==0);
        assert(used.remove(last).is_empty());
        assert forall |id:usize| #[trigger] used.contains(id) implies id==last by {
            if id!=last {assert(used.remove(last).contains(id));}
        }
        let (shard,_)=locate(last);
        Some((shard,advance(shard,count)))
    } else {
        None
    }
}
}

include!("../src/region_steps.rs");
macro_rules! checked_region {
    (fn claim_region($c:ident:&mut usize) $claim:block
     fn release_region($r:ident:&mut usize) $release:block
     fn skip_region($s:ident:usize,$n:ident:usize,$b:ident:usize)->(usize,usize) $skip:block) => {
        verus! {
            fn claim_region($c:&mut usize)
                requires *old($c)<56,
                ensures *final($c)==*old($c)+1,
            $claim
            fn release_region($r:&mut usize)
                requires 0<*old($r),
                ensures *final($r)+1==*old($r),
            $release
            fn skip_region($s:usize,$n:usize,$b:usize)->(out:(usize,usize))
                requires $s<$n,0<$b<=$n,
                ensures out.0<$n,out.1<$b,{
                    let len=$b-out.1;
                    &&& $s+len<=$n
                    &&& $s+len<=($s as int/8+1)*8
                    &&& out.0==if $s+len==$n {0int} else {$s+len}
                },
            $skip
        }
    }
}
region_steps!(checked_region);

verus! {
// The count covers both live and quarantined members. Retiring with a
// wake in flight preserves membership until the stale dequeue.
fn enter_region(used:&mut usize,id:usize,Ghost(members):Ghost<Set<usize>>)
    requires *old(used)==members.len(),members.len()<56,!members.contains(id),
    ensures *final(used)==members.insert(id).len(),
{
    claim_region(used);
}

fn exit_region(used:&mut usize,id:usize,debt:bool,Ghost(members):Ghost<Set<usize>>)
    requires *old(used)==members.len(),members.contains(id),
    ensures debt ==> *final(used)==members.len() && *final(used)>0,
        !debt ==> *final(used)==members.remove(id).len(),
{
    if !debt {release_region(used);}
}

// A survivor's word can never lie in the skipped part of an empty
// region, including the short final block and a wrapped scan.
fn skip_empty(cursor:usize,count:usize,budget:usize,id:usize,Ghost(used):Ghost<Set<usize>>)
        ->(out:(usize,usize))
    requires cursor<count,0<budget<=count,used.contains(id),id as int/7<count,
        forall|x:usize| #[trigger] used.contains(x) ==> x as int/56!=cursor as int/8,
    ensures out.0<count,out.1<budget,
        !(cursor<=id as int/7<cursor+budget-out.1),
        distance(cursor as int,id as int/7,count as int)<budget ==>
            distance(out.0 as int,id as int/7,count as int)<out.1,
{
    let step=skip_region(cursor,count,budget);
    assert(id as int/56!=cursor as int/8);
    step
}
}

verus! {
// Specializing a one-word scan leaves the same cursor and index as the
// full scan, even after an idle reset followed by growth.
fn sole_word(cursor:usize,count:usize,byte:u8)->(out:usize)
    requires cursor<count,count==1,byte<7,
    ensures out==byte,
{
    let next=advance(cursor,count);
    assert(next==cursor);
    let slot=restore(0,byte);
    let regular=restore(cursor,byte);
    assert(slot==regular);
    slot
}
}

include!("../src/ticket_storage.rs");
macro_rules! checked_storage {
    (fn install_route<T>($cache:ident:&mut Option<T>,$incoming:ident:Option<T>)->bool $bind:block
     fn selected_route<T>($cell:ident:&Option<T>,$flag:ident:bool)->Option<&T> $active:block
     fn unwind_route<T>($spare:ident:&mut Option<T>,$embedded:ident:bool)->Option<T> $take:block) => {
        verus! {
            fn install_route<T>($cache:&mut Option<T>,$incoming:Option<T>)->(out:bool)
                requires $incoming.is_some() ==> old($cache).is_none(),
                ensures out==$incoming.is_none(),
                    *final($cache)==if out {*old($cache)} else {$incoming},
            $bind
            fn selected_route<T>($cell:&Option<T>,$flag:bool)->(out:Option<&T>)
                ensures out.is_some()==(!$flag && $cell.is_some()),
                    out.is_some() ==> *out.unwrap()==$cell.unwrap(),
            $active
            fn unwind_route<T>($spare:&mut Option<T>,$embedded:bool)->(out:Option<T>)
                ensures out==if $embedded {None} else {*old($spare)},
                    *final($spare)==if $embedded {*old($spare)} else {None},
            $take
        }
    }
}
route_storage!(checked_storage);

verus! {
fn embedded_between<T>(cache:&mut Option<T>,next:T)->(old_signal:Option<T>)
    ensures old_signal==*old(cache),*final(cache)==Some(next),
{
    let embedded=install_route(cache,None);
    let chosen=selected_route(cache,embedded && !cfg!(pick_spare_control));
    assert(chosen.is_none());
    let removed=unwind_route(cache,embedded);
    assert(removed.is_none());
    let old_signal=cache.take();
    let fresh=install_route(cache,Some(next));
    let active=selected_route(cache,fresh);
    assert(active.is_some() && *active.unwrap()==next);
    old_signal
}
}

verus! {
// A scan may finish early by consuming a predecessor elsewhere. With
// earlier misses and a fixed owner snapshot it must reach this word.
// The region counts need only overapproximate occupancy.
pub open spec fn occupied_regions(used:Set<usize>,regions:Seq<usize>)->bool {
    forall|x:usize| #[trigger] used.contains(x) ==>
        x as int/56 < regions.len() && 0 < regions[x as int/56]
}
pub fn reach_pending(extent:usize,free:usize,capacity:usize,last:usize,
        live:bool,draining:bool,mut cursor:usize,id:usize,regions:&Vec<usize>,
        Ghost(used):Ghost<Set<usize>>)->(out:usize)
    requires covers(used,extent),used.contains(id),free+used.len()==capacity,
        cursor<extent,(live||draining)==used.contains(last),
        occupied_regions(used,regions@),extent<=regions@.len()*8,
    ensures out==id as int/7,out<extent,
{
    let count=scan_extent(extent,free,capacity);
    assert(used.len()>0);
    if count==1 {return 0;}
    if count>8 {
        if let Some((shard,_))=singleton_route(free,capacity,last,live,draining,count,cursor,Ghost(used)) {
            assert(shard as int*7<=id<shard as int*7+7);
            return shard;
        }
    }
    let sparse=sparse_scan(count,capacity,free);
    let target=locate(id).0;
    assert(target==id as int/7);
    let mut budget=count;
    while budget>0
        invariant count==extent,cursor<count,target<count,target==id as int/7,
            used.contains(id),occupied_regions(used,regions@),extent<=regions@.len()*8,
            distance(cursor as int,target as int,count as int)<budget<=count,
        decreases budget,
    {
        let block=word_location(cursor).0;
        assert(block==cursor as int/8);
        let occupied=if cfg!(skip_busy_control) {0usize} else {regions[block]};
        if sparse && occupied==0 {
            assert forall |x:usize| #[trigger] used.contains(x) implies x as int/56!=cursor as int/8 by {
                assert(0 < regions@[x as int/56]);
                assert(occupied>0 || x as int/56!=cursor as int/8);
            }
            let next=skip_empty(cursor,count,budget,id,Ghost(used));
            cursor=next.0;
            budget=next.1;
        } else {
            if cursor==target {return cursor;}
            cursor=visit(cursor,target,count);
            budget-=1;
        }
    }
    assert(false);
    0
}
}

verus! {
// A successful earlier probe can end this tick, and admission may
// grow the active extent before the next call. Measure the remaining
// distance in allocated words, including any unused tail.
pub fn foreign_visit(cursor:usize,count:usize,words:usize,budget:usize,id:usize,
        free:usize,capacity:usize,regions:&Vec<usize>,Ghost(used):Ghost<Set<usize>>)
        ->(out:(usize,usize))
    requires cursor<count<=words,0<budget<=count,count<=regions@.len()*8,
        free<=capacity,covers(used,count),used.contains(id),occupied_regions(used,regions@),
        cursor!=id as int/7,
    ensures out.0<count,out.1<budget,
        0<=distance(out.0 as int,id as int/7,words as int)<
            distance(cursor as int,id as int/7,words as int)<words,
{
    let block=word_location(cursor).0;
    assert(block==cursor as int/8);
    if sparse_scan(count,capacity,free) && regions[block]==0 {
        assert forall|x:usize| #[trigger] used.contains(x) implies x as int/56!=cursor as int/8 by {
            assert(regions@[x as int/56]>0);
        }
        let next=skip_region(cursor,count,budget);
        assert(id as int/56!=cursor as int/8);
        assert(!(cursor<=id as int/7<cursor+budget-next.1));
        next
    } else {
        let target=locate(id).0;
        (visit_with_growth(cursor,target,count,words),budget-1)
    }
}
}
