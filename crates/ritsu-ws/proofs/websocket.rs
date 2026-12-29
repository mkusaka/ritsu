#![feature(proc_macro_hygiene)]
#[path = "../src/frame/rules.rs"]
mod rules;
use vstd::prelude::*;
fn main() {}

verus! {
// Only the consumed prefix belongs to this frame, even when a second
// frame follows it or the first part already finishes the payload.
fn split(input: &[u8], cut: usize, received: usize, length: usize)
    requires cut <= input.len(), received <= length,
{
    let mut whole = received;
    let mut parts = received;
    let mut used = 0;
    let mut left = 0;
    let mut right = 0;
    let n = rules::consume(&mut whole, length, &mut used, input.len());
    let a = rules::consume(&mut parts, length, &mut left, cut);
    let b = rules::consume(&mut parts, length, &mut right, input.len() - cut);
    assert(whole == parts && n == a + b);
    assert(input@.take(n as int) =~= input@.take(a as int) + input@.subrange(cut as int, cut + b));
}
}
