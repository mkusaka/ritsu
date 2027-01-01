#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/hpack/bits.rs"]
mod bits;
#[path = "../src/h2/hpack/bounds.rs"]
pub(crate) mod bounds;
#[path = "../src/h2/hpack/decode.rs"]
mod decode;
#[path = "../src/h2/hpack/encode.rs"]
mod encode;
use bits::Error;
use decode::Block;
#[path = "specs/hpack_bits.rs"]
mod hpack_bits;
#[path = "../src/packed.rs"]
mod packed;
#[path = "specs/hpack_round_trip.rs"]
mod round_trip;
use bounds::*;
fn main() {}

verus! {
proof fn sent_step(t: decode::Fixed, fs: Seq<Field>, prior: Seq<u8>, bytes: Seq<u8>, never: bool)
    requires fs.len() > 0, prior.len() < bytes.len(), encode::sent(t, fs.drop_last(), prior),
        bytes.take(prior.len() as int) == prior, never == encode::promoted(fs.last()),
        encode::representation(t, fs.last(), never, bytes.skip(prior.len() as int)),
    ensures encode::sent(t, fs, bytes),
{
    assert(bytes =~= prior + bytes.skip(prior.len() as int));
    reveal_with_fuel(encode::sent, 2);
}

spec fn resolve(fixed: decode::Fixed, table: Seq<Item>, i: usize) -> Option<(Seq<u8>, Seq<u8>)> {
    if i == 0 || i > 61 + table.len() { None }
    else if i <= 61 { Some((fixed@[i - 1].0@, fixed@[i - 1].1@)) }
    else { Some((table[i - 62].name, table[i - 62].value)) }
}

spec fn instruction(fixed: decode::Fixed, tree: bits::Tree, table: Seq<Item>,
    s: Seq<u8>, room: nat, f: Item, rest: Seq<u8>) -> bool {
    let tag = s[0];
    let mask = if tag >= 128 { 127u8 } else if tag >= 64 { 63u8 } else { 15u8 };
    let p = parsed(s, mask);
    let (idx, k) = p.unwrap();
    let tail = s.skip(k as int);
    let entry = resolve(fixed, table, idx);
    &&& s.len() > rest.len()
    &&& p.is_some()
    &&& tag < 32 || tag >= 64
    &&& f.sensitive == (16 <= tag < 32)
    &&& if tag >= 128 {
        entry == Some((f.name, f.value)) && tail == rest
    } else {
        let name = if idx == 0 { decode::text(tree, tail, room) }
            else if entry.is_some() { Some((entry.unwrap().0, tail)) } else { None };
        &&& name.is_some()
        &&& name.unwrap().0 == f.name
        &&& f.name.len() <= room
        &&& decode::text(tree, name.unwrap().1, (room - f.name.len()) as nat) == Some((f.value, rest))
    }
}

spec fn change(before: Seq<Item>, after: Seq<Item>, limit: usize, tag: u8, f: Item) -> bool {
    if tag < 64 || tag >= 128 { after == before }
    else if charge_of(f) > limit { after.len() == 0 }
    else {
        &&& after.len() > 0
        &&& after[0] == f
        &&& retained(before, after.drop_first(), (limit - charge_of(f)) as usize)
    }
}

spec fn allowance(block: decode::Block, fields: Seq<Item>) -> nat {
    let left = decode::budget(block) - bytes(fields) - 32;
    if left < 8192 { left as nat } else { 8192nat }
}

spec fn history(start: decode::Decoder, input: Seq<u8>, fixed: decode::Fixed, tree: bits::Tree,
    block: decode::Block, fields: Seq<Item>, rest: Seq<u8>, table: Seq<Item>, cap: usize) -> bool
    decreases fields.len(),
{
    if fields.len() == 0 {
        &&& leading(input, start.limit, 0) == Some((rest, cap))
        &&& rest.len() <= input.len()
        &&& if rest.len() == input.len() { table == start.entries@ }
            else { retained(start.entries@, table, parsed(input, 31).unwrap().0) }
    } else {
        let room = allowance(block, fields.drop_last());
        exists|s: Seq<u8>, before: Seq<Item>|
            history(start, input, fixed, tree, block, fields.drop_last(), s, before, cap) &&
            #[trigger] instruction(fixed, tree, before, s, room, fields.last(), rest) &&
            change(before, table, cap, s[0], fields.last())
    }
}

proof fn extend(start: decode::Decoder, input: Seq<u8>, fixed: decode::Fixed, tree: bits::Tree,
    block: decode::Block, fields: Seq<Item>, rest: Seq<u8>, table: Seq<Item>, cap: usize,
    s: Seq<u8>, before: Seq<Item>, room: nat)
    requires
        fields.len() > 0,
        room == allowance(block, fields.drop_last()),
        history(start, input, fixed, tree, block, fields.drop_last(), s, before, cap),
        instruction(fixed, tree, before, s, room, fields.last(), rest),
        change(before, table, cap, s[0], fields.last()),
    ensures history(start, input, fixed, tree, block, fields, rest, table, cap),
{
    reveal_with_fuel(history, 2);
}

proof fn weight_fits(i: nat)
    requires 1 <= i <= 10,
    ensures weight(i) <= u64::MAX,
{
    assert(weight(10) == 9223372036854775808nat) by (compute);
    assert(weight(i) <= weight(10)) by {
        reveal_with_fuel(weight, 11);
    }
}

proof fn next_bytes(s: Seq<Item>, i: int)
    requires 0 <= i < s.len(),
    ensures bytes(s.take(i)) + charge_of(s[i]) == bytes(s.take(i+1)) <= bytes(s),
    decreases s.len() - i,
{
    assert(s.take(i+1).drop_last() =~= s.take(i));
    assert(s.take(i+1).last() == s[i]);
    reveal_with_fuel(bytes, 2);
    if i+1 < s.len() { next_bytes(s, i+1); } else { assert(s.take(i+1) =~= s); }
}

proof fn prepend(s: Seq<Item>, f: Item)
    ensures
        bytes(s.insert(0, f)) == bytes(s) + charge_of(f),
        s.insert(0, f).drop_first() == s,
        s.insert(0, f)[0] == f,
        s.insert(0, f).len() == s.len() + 1,
    decreases s.len(),
{
    assert(s.insert(0, f).drop_first() =~= s);
    reveal_with_fuel(bytes, 2);
    if s.len() > 0 {
        prepend(s.drop_last(), f);
        assert(s.insert(0, f).drop_last() =~= s.drop_last().insert(0, f));
        assert(s.insert(0, f).last() == s.last());
    } else {
        assert(s.insert(0, f).last() == f);
    }
}
}
