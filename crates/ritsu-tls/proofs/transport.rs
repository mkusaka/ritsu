#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/stream/output.rs"]
mod output;
#[path = "../src/stream/steps.rs"]
mod steps;
#[path = "../src/stream/window.rs"]
mod window;
use window::{Window, INPUT};
fn main() {}

verus! {
// An arbitrary cut, including zero progress, leaves exactly the suffix.
// The same invariant permits another cut until and only until refill.
fn short_input(mut w: Window, bytes: &[u8], used: usize)
    requires bytes.len() == INPUT, w.start <= w.end <= INPUT, used <= w.end - w.start,
{
    let before = w.input(bytes);
    let prefix = &before[..used];
    w.consume(used);
    let rest = w.input(bytes);
    assert(before@ =~= prefix@ + rest@);
    let drained = w.empty();
    assert(drained == (used == before.len()));
}

fn next_batch(mut w: Window, bytes: &[u8], n: usize)
    requires w.start == w.end, bytes.len() == INPUT, n <= INPUT,
{
    w.refill(n);
    let batch = w.input(bytes);
    assert(batch@ == bytes@.take(n as int));
    let eof = w.empty();
    assert(eof == (n == 0));
}

fn retry_shutdown(mut closed: bool) {
    let first = steps::begin_close(&mut closed);
    let again = steps::begin_close(&mut closed);
    assert(!again);
}
}
