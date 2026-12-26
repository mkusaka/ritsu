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

            fn advance($s: usize, $n: usize) -> (out: usize)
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

spec fn distance(cursor: int, target: int, count: int) -> int {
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
    (fn word_location($s:ident:usize)->(usize,u8) $body:block) => {
        verus! {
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
