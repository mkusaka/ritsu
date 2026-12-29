#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/hpack/bits.rs"]
mod bits;
#[path = "../src/h2/hpack/bounds.rs"]
mod bounds;
#[path = "../src/h2/hpack/decode.rs"]
mod decode;
use bounds::*;
fn main() {}

verus! {
proof fn prepend(s: Seq<Field>, f: Field)
    ensures
        size(s.insert(0, f)) == size(s) + cost(f),
        s.insert(0, f).drop_first() == s,
        s.insert(0, f)[0] == f,
        s.insert(0, f).len() == s.len() + 1,
    decreases s.len(),
{
    assert(s.insert(0, f).drop_first() =~= s);
    reveal_with_fuel(size, 2);
    if s.len() > 0 {
        prepend(s.drop_last(), f);
        assert(s.insert(0, f).drop_last() =~= s.drop_last().insert(0, f));
        assert(s.insert(0, f).last() == s.last());
    } else {
        assert(s.insert(0, f).last() == f);
    }
}
}
