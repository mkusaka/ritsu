#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/stream/fanout.rs"]
mod fanout;
#[path = "../src/stream/turn.rs"]
mod turn;
use fanout::*;
fn main() {}

verus! {
// A cancelled caller can be replaced without invalidating the opposite half.
fn replace_then_wake<W,D: Dispatch<W>>(pair: &mut Pair<W>, reader: W, writer: W, d: &mut D)
    ensures *final(pair) == (None, None),
        calls::<D,W>(*final(d)) == calls::<D,W>(*old(d)).push(reader).push(writer),
{
    register(pair, Side::Write, writer);
    register(pair, Side::Read, reader);
    let both = detach(pair);
    deliver(both, None, d);
}
}
