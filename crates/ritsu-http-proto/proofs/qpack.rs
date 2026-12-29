#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h3/qpack/types.rs"]
mod types;
use types::Error;
#[path = "../src/h3/qpack/stream.rs"]
mod stream;
use stream::*;
fn main() {}

verus! {
proof fn concat(s: Instructions, a: Seq<u8>, b: Seq<u8>)
    ensures advance(s, a + b) == advance(advance(s, a), b),
    decreases b.len(),
{
    if b.len() > 0 {
        concat(s, a, b.drop_last());
        assert((a+b).drop_last() =~= a+b.drop_last());
        assert((a+b).last() == b.last());
    } else {
        assert(a+b =~= a);
    }
}

fn split(s: Instructions, bytes: &[u8], cut: usize)
    requires cut <= bytes.len(),
{
    let mut whole = s;
    let mut pieces = s;
    let once = whole.feed(bytes);
    let a = &bytes[..cut];
    let b = &bytes[cut..];
    let _ = pieces.feed(a);
    let twice = pieces.feed(b);
    proof { concat(s, a@, b@); }
    assert(a@ + b@ =~= bytes@);
    assert(whole == pieces && once == twice);
}
}
