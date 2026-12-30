//! Field separation not already proved by a protocol root.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/metrics/word.rs"]
mod sample_word;

verus! {

fn sample(previous: u64, publisher: u64, runnable: u64, poll: u64) -> (out: [u64; 4])
    ensures out@[0] == previous & 127, out@[1] == publisher & 127,
        out@[2] == if runnable / 1000 <= 0xff_ffff { runnable / 1000 } else { 0xff_ffff },
        out@[3] == if poll / 1000 <= 0xff_ffff { poll / 1000 } else { 0xff_ffff },
{
    let route = sample_word::route(previous, publisher, runnable);
    assert(route >> 38 == 0) by(bit_vector) requires route >> 14 <= 0xff_ffff;
    let pair = sample_word::complete(route, poll);
    assert(pair & 127 == route & 127 && (pair >> 7) & 127 == (route >> 7) & 127
        && (pair >> 14) & 0xff_ffff == route >> 14) by(bit_vector)
        requires pair & 0x3f_ffff_ffff == route, route >> 38 == 0;
    sample_word::fields(pair)
}

fn main() {}
}

// Each set/clear in a runtime worker map changes only the target worker.
macro_rules! bitmap {
    ($name:ident, $word:ty, $width:literal) => { verus! {
        proof fn $name(w: $word, target: u32, other: u32)
            requires target < $width, other < $width, target != other,
            ensures ((w | ((1 as $word) << target)) & ((1 as $word) << other)) == w & ((1 as $word) << other),
                ((w & !((1 as $word) << target)) & ((1 as $word) << other)) == w & ((1 as $word) << other),
        {
            let one: $word = 1;
            assert(((w | (one << target)) & (one << other)) == w & (one << other)
                && ((w & !(one << target)) & (one << other)) == w & (one << other))
                by(bit_vector) requires target < $width, other < $width, target != other, one == 1;
        }
    } };
}
bitmap!(workers64, u64, 64);
bitmap!(workers32, u32, 32);
