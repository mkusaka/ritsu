#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/stream/output.rs"]
mod output;
#[path = "../src/stream/fault.rs"]
mod fault;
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

fn both_halves<E: fault::Error<K>, K: Copy>(error: E) {
    let mut slot = Some(fault::Fault::Fresh(error));
    let first = fault::check::<E, K>(&mut slot);
    let second = fault::check::<E, K>(&mut slot);
    assert(first == Err(error));
    assert(second.is_err() && fault::kind::<E, K>(second.unwrap_err()) == fault::kind::<E, K>(error));
    assert(slot.is_some());
}

fn retry_shutdown<C: steps::Notify>(mut conn: C) {
    let ghost earlier = steps::requests(conn);
    let mut closed = false;
    steps::begin_close(&mut closed, &mut conn);
    steps::begin_close(&mut closed, &mut conn);
    assert(steps::requests(conn) == earlier.push(None));
    assert(steps::requests(conn).drop_last() == earlier);
}
}
