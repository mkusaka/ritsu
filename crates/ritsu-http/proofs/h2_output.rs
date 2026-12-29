#![feature(proc_macro_hygiene, allocator_ext)]
#[path = "../../ritsu-http-proto/proofs/h2_streams.rs"]
mod streams;
use streams::{h2, Key, Streams};
use vstd::prelude::*;
#[path = "../src/h2/credit.rs"]
mod credit;
#[path = "../src/h2/output.rs"]
mod output;
#[path = "../src/h2/slot.rs"]
mod slot;
#[path = "../src/h2/locked.rs"]
mod locked;
#[path = "../src/h2/ledger.rs"]
mod ledger;
use ledger::{Amount, Counter, net};
use slot::Slot;
use output::*;
fn main() {}

verus! {
// Induction at an arbitrary poll cut. No assumption that either slice
// finished, or that the previous flush reached the previous write.
fn poll<C: Batch, P: Payload, W: Transport>(c: &mut C, p: &mut Option<(P, usize)>, io: &mut W,
    selected: u64, flushed: &mut u64, mut dirty: bool, try_flush: bool) -> bool
    requires valid(*old(c), *old(p)),
        selected == accepted(*old(io)).len() + remaining(*old(c), *old(p)).len(),
        *old(flushed) == covered(*old(io)) <= accepted(*old(io)).len(),
    ensures valid(*final(c), *final(p)),
        accepted(*old(io)).is_prefix_of(accepted(*final(io))),
        accepted(*final(io)) + remaining(*final(c), *final(p)) == accepted(*old(io)) + remaining(*old(c), *old(p)),
        selected == accepted(*final(io)).len() + remaining(*final(c), *final(p)).len(),
        *final(flushed) == covered(*final(io)),
        *old(flushed) <= *final(flushed) <= accepted(*final(io)).len(),
        *final(flushed) > *old(flushed) ==> try_flush && *final(flushed) == accepted(*final(io)).len(),
{
    if pending(c, p) != 0 {
        match attempt(c, p, io) {
            Err(()) | Ok(Some(0)) => return false,
            Ok(Some(_)) => dirty = true,
            Ok(None) => (),
        }
    }
    !try_flush || !dirty || flush(io, selected, pending(c, p), flushed, &mut dirty).is_ok()
}

// Arbitrary polls after selection. A close can precede publication under
// the lock, even after the driver claimed the byte offset. At the final
// cut force teardown rather than assume a stalled transport makes progress.
fn settle<T, C: Batch, P: Payload, W: Transport>(initial_c: C, initial_p: Option<(P, usize)>, io: &mut W,
    selected: u64, mut flushed: u64, end: u64, initial: Slot<T>, turns: usize,
    close_at: usize, race: bool) -> (success: bool)
    requires valid(initial_c, initial_p), selected == accepted(*old(io)).len() + remaining(initial_c, initial_p).len(),
        flushed == covered(*old(io)) <= accepted(*old(io)).len(),
        flushed < end <= selected, initial == Slot::Sending || initial == Slot::Closed,
    ensures success ==> end <= covered(*final(io)) <= accepted(*final(io)).len(),
        accepted(*final(io)).is_prefix_of(accepted(*old(io)) + remaining(initial_c, initial_p)),
        success && end == selected ==> accepted(*final(io)) == accepted(*old(io)) + remaining(initial_c, initial_p),
        initial == Slot::Closed ==> !success,
{
    let mut c = initial_c;
    let mut p = initial_p;
    let mut slot = initial;
    let ghost wire = accepted(*io) + remaining(c, p);
    let mut receipt = Some(end);
    let mut i = 0;
    while i < turns
        invariant i <= turns, valid(c, p), receipt == Some(end),
            selected == wire.len(), wire == accepted(*io) + remaining(c, p),
            wire == accepted(*old(io)) + remaining(initial_c, initial_p),
            flushed == covered(*io) <= accepted(*io).len(),
            slot == initial, slot == Slot::Sending || slot == Slot::Closed,
        decreases turns - i,
    {
        if i == close_at && !race { break; }
        if !poll(&mut c, &mut p, io, selected, &mut flushed, true, true) { break; }
        if locked::take_covered(&mut receipt, flushed) {
            if i == close_at { let _ = slot.close(); }
            slot.flush();
            let again = locked::take_covered(&mut receipt, u64::MAX);
            assert(!again);
            let r = slot.receipt();
            assert(r != Ok(false));
            assert(initial == Slot::Closed ==> r.is_err());
            assert(accepted(*io).is_prefix_of(wire));
            if end == selected { assert(accepted(*io) =~= wire); }
            return r.is_ok();
        }
        if i == close_at { break; }
        i += 1;
    }
    assert(accepted(*io).is_prefix_of(wire));
    let _ = slot.close();
    slot.flush();
    let r = slot.receipt();
    assert(r.is_err());
    false
}

// A terminal command through the actual queue, both wire layouts, any
// number of short polls, and resolution. No credit operation during retry.
fn terminal_command<C: Batch, P: credit::Command, W: Transport, A: Counter>(
    mut c: C, item: P, key: Key, streams: &mut Streams, io: &mut W,
    server: &mut A, used: &mut A, queued: &mut A, limit: usize,
    mut selected: u64, flushed: u64, turns: usize, close_at: usize, race: bool) -> (success: bool)
    requires prefix(c).len() == 0, selected == accepted(*old(io)).len(),
        flushed == covered(*old(io)) <= selected, selected + 9 + bytes(item).len() <= u64::MAX,
        credit::terminal(item), 0 < bytes(item).len() <= 16384,
        streams::valid(*old(streams)), streams::suffix(*old(streams),key,credit::left(item,0)),
        !credit::headers(item) ==> streams::allowance(*old(streams),key) == bytes(item).len(),
        net(*old(server)) >= 0, net(*old(used)) >= 0, net(*old(queued)) >= 0,
    ensures net(*final(server)) == net(*old(server)), net(*final(used)) == net(*old(used)),
        net(*final(queued)) == net(*old(queued)),
        ({
            let n = bytes(item).len() as usize;
            let wire = accepted(*old(io)) + credit::frame(item, 0, key, n);
            let debit: u32 = if credit::headers(item) { 0 } else { n as u32 };
            &&& streams::committed(*old(streams),*final(streams),key,debit,true) || (!success && *final(streams) == *old(streams))
            &&& accepted(*final(io)).is_prefix_of(wire)
            &&& success ==> accepted(*final(io)) == wire && covered(*final(io)) == wire.len()
        }),
{
    let n = item.data().len();
    let Some(mut charge) = ledger::reserve(server, used, queued, limit, n, true) else { return false; };
    let mut q = [None, None];
    let mut slot = Slot::Empty;
    let r = locked::enqueue(&mut q, &mut slot, item, true);
    assert(r.is_ok());
    let mut cmd = locked::dequeue(&mut q, &mut slot);
    assert(cmd == Some(item));
    let mut payload = None;
    let mut pos = 0;
    let choice = credit::select(&mut c, &mut payload, &mut selected, streams, (key,false), &mut cmd, &mut pos);
    assert(choice == Some(true) && cmd.is_none());
    let ok = settle(c, payload, io, selected, flushed, selected, slot, turns, close_at, race);
    ledger::shrink(server, used, queued, &mut charge, 0);
    ok
}

spec fn sum(q: Seq<Amount>, output: bool) -> int
    decreases q.len(),
{
    if q.len() == 0 { 0 } else {
        sum(q.drop_last(), output) + if !output || q.last().output { q.last().n as int } else { 0 }
    }
}

proof fn nonnegative(q: Seq<Amount>, output: bool)
    ensures sum(q, output) >= 0,
    decreases q.len(),
{
    if q.len() > 0 { nonnegative(q.drop_last(), output); }
}

// Execute any number of reservations with optional immediate shrink, then
// discharge each surviving owner. Failed attempts can occur at any counter.
fn account<C: Counter>(server: &mut C, used: &mut C, queued: &mut C, limit: usize,
    requests: &[(usize, bool, usize)])
    requires net(*old(server)) >= 0, net(*old(used)) >= 0, net(*old(queued)) == 0,
    ensures net(*final(server)) == net(*old(server)), net(*final(used)) == net(*old(used)), net(*final(queued)) == 0,
{
    let mut live: Vec<Amount> = Vec::new();
    let mut i = 0;
    while i < requests.len()
        invariant i <= requests.len(), net(*old(server)) >= 0, net(*old(used)) >= 0,
            net(*server) == net(*old(server)) + sum(live@, false),
            net(*used) == net(*old(used)) + sum(live@, false),
            net(*queued) == sum(live@, true),
        decreases requests.len() - i,
    {
        proof { nonnegative(live@, false); nonnegative(live@, true); }
        let (n, output, keep) = requests[i];
        if let Some(mut a) = ledger::reserve(server, used, queued, limit, n, output) {
            if keep < n { ledger::shrink(server, used, queued, &mut a, keep); }
            let ghost prior = live@;
            live.push(a);
            assert(live@.drop_last() =~= prior);
        }
        i += 1;
    }
    while live.len() > 0
        invariant net(*old(server)) >= 0, net(*old(used)) >= 0,
            net(*server) == net(*old(server)) + sum(live@, false),
            net(*used) == net(*old(used)) + sum(live@, false),
            net(*queued) == sum(live@, true),
        decreases live.len(),
    {
        let ghost prior = live@;
        let mut a = live.pop().unwrap();
        assert(live@ =~= prior.drop_last());
        proof { nonnegative(live@, false); nonnegative(live@, true); }
        ledger::shrink(server, used, queued, &mut a, 0);
    }
}

fn handover<C: Counter>(server: &mut C, used: &mut C, queued: &mut C, limit: usize,
    buf: &mut Vec<u8>, replacement: Vec<u8>, len: usize)
    requires net(*old(server)) >= 0, net(*old(used)) >= 0, net(*old(queued)) >= 0,
        len <= old(buf).len() == 16384, replacement.len() == 16384,
    ensures net(*final(server)) == net(*old(server)), net(*final(used)) == net(*old(used)),
        net(*final(queued)) == net(*old(queued)),
{
    let mut pages = std::collections::VecDeque::new();
    if let Some(a) = ledger::reserve(server, used, queued, limit, 16384, false) {
        ledger::install(&mut pages, buf, replacement, len, a);
        let (page, mut held) = pages.pop_front().unwrap();
        assert(page@ == old(buf)@.take(len as int) && held.n == 16384);
        ledger::shrink(server, used, queued, &mut held, 0);
        assert(pages@.len() == 0);
    }
}

fn teardown<C: Counter>(server: &mut C, used: &mut C, queued: &mut C, base: usize, limit: usize,
    requests: &[(usize, bool, usize)])
    requires net(*old(server)) == base, net(*old(used)) == base, net(*old(queued)) == 0,
    ensures net(*final(server)) == 0, net(*final(used)) == base, net(*final(queued)) == 0,
{
    account(server, used, queued, limit, requests);
    server.release(base);
}

fn abandon<T>(mut q: [Option<T>; 2], mut slot: Slot<T>, item: T)
    requires locked::packed(q), slot == Slot::Empty,
{
    let r = locked::enqueue(&mut q, &mut slot, item, true);
    assert(r.is_ok());
    let (discarded, _) = locked::close(&mut q, &mut slot);
    assert(discarded == Slot::Ready(item));
    let (again, _) = locked::close(&mut q, &mut slot);
    assert(again == Slot::Closed);
    let next = locked::dequeue(&mut q, &mut slot);
    assert(next.is_none());
    let r = slot.receipt();
    assert(r.is_err());
}
}
