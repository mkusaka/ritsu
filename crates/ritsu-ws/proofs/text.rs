#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "support/text.rs"]
mod text;
#[path = "../src/utf8.rs"]
mod utf8;
use vstd::prelude::*;
use vstd::utf8::{encode_utf8, valid_utf8};
fn main() {}

verus! {
fn split(bytes: &[u8], at: usize)
    requires at <= bytes.len(),
{
    let mut u = utf8::Utf8::new();
    let mut s = String::new();
    let (a, b) = bytes.split_at(at);
    assert(a@ + b@ =~= bytes@);
    if u.push(a, &mut s).is_err() {
        assert(!valid_utf8(a@ + b@));
    } else if u.push(b, &mut s).is_err() {
        assert(bytes@ + Seq::empty() =~= bytes@);
        assert(!valid_utf8(bytes@ + Seq::empty()));
    } else {
        let complete = u.is_complete();
        assert(complete == valid_utf8(bytes@));
        assert(complete ==> encode_utf8(s@) == bytes@);
    }
}
}
