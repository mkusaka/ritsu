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
// An arbitrary iteration, also the first after any number of input waits.
fn publication<S>(shared: S, _other: S, handshaking: bool, tickets: bool, failed: bool, sent: Result<(), u8>)
    -> (done: Option<steps::Complete<S>>)
    ensures done.is_some() == (!handshaking && !failed && (tickets || sent.is_ok())),
        done.is_some() ==> steps::owner(done.unwrap()) == shared,
{
    let observe = |_: &S| -> (v: (bool, bool, bool))
        ensures v == (handshaking, tickets, failed)
    { (handshaking, tickets, failed) };
    match steps::flight(shared, observe) {
        steps::Flight::Tickets(done) => Some(done),
        steps::Flight::Flush(next) => {
            let flush = next.shared();
            assert(*flush == shared);
            match steps::resume(next, sent) {
                Ok(steps::Resume::Done(done)) => { let write = done.shared(); assert(*write == shared); Some(done) },
                Ok(steps::Resume::Read(s)) => { assert(s == shared); None },
                Err(_) => None,
            }
        },
    }
}

// An arbitrary cut, including zero progress, leaves exactly the suffix.
// The same invariant permits another cut until and only until refill.
fn short_input(mut w: Window, bytes: &[u8], used: usize)
    requires 0 < bytes.len() <= INPUT, w.start <= w.end <= bytes.len(), used <= w.end - w.start,
{
    let ghost full = w.end == bytes.len();
    let before = w.input(bytes);
    let prefix = &before[..used];
    w.consume(used);
    let rest = w.input(bytes);
    assert(before@ =~= prefix@ + rest@);
    let drained = w.empty();
    assert(drained == (used == before.len()));
    let change = w.replacement(bytes.len(), false);
    assert(change.is_some() == (drained && bytes.len() < INPUT && full));
    let after = w.input(bytes);
    assert(before@ =~= prefix@ + after@);
}

// A new allocation can contain arbitrary bytes: none may become input.
fn publication_window(mut w: Window, bytes: &[u8], small: &[u8])
    requires w.start <= w.end <= bytes.len() == INPUT, small.len() == 256,
{
    let before = w.input(bytes);
    let change = w.replacement(bytes.len(), true);
    assert(change.is_some() == (before.len() == 0));
    let after = match change {
        Some(n) => { assert(n == small.len()); w.input(small) },
        None => w.input(bytes),
    };
    assert(before@ =~= after@);
}

fn next_batch(mut w: Window, bytes: &[u8], n: usize)
    requires w.start == w.end, 0 < bytes.len() <= INPUT, n <= bytes.len(),
{
    w.refill(n);
    let batch = w.input(bytes);
    assert(batch@ == bytes@.take(n as int));
    let eof = w.empty();
    assert(eof == (n == 0));
}

fn both_halves<E: fault::Error<K>, K: Copy>(error: E) {
    let mut slot = None;
    fault::record(&mut slot, Err(error));
    let first = fault::check::<E, K>(&mut slot);
    let second = fault::check::<E, K>(&mut slot);
    assert(first == Err(error));
    assert(second.is_err() && fault::kind::<E, K>(second.unwrap_err()) == fault::kind::<E, K>(error));
    assert(slot.is_some());
}

// A later caller (including shutdown) drives the same sender. No progress premise.
fn resume_records<P,E,S: output::Writer<P,E>,H>(done: &steps::Complete<H>, io: &mut S, parts: &[P])
    requires output::intact(*old(io)),
{
    use output::*;
    let ghost before = *io;
    let result = write(done, io, parts);
    let ghost cut = *io;
    let ready = records(io);
    assert(result.is_none() ==> accepted(*io) == accepted(before));
    if let Some(Ok(n)) = result {
        assert(accepted(*io) == accepted(before) + offered(parts@).take(n as int));
    }
    if !io.failed() {
        assert(sent(before).is_prefix_of(sent(*io)));
        assert(collected(before).is_prefix_of(collected(cut)));
        assert(collected(cut).is_prefix_of(sent(*io) + remaining(*io)));
        if ready {
            assert(collected(cut).is_prefix_of(sent(*io)));
        }
    }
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
