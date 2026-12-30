#![feature(proc_macro_hygiene)]
use vstd::{future::*, prelude::*};
use std::future::Future;
#[path = "../src/stream/output.rs"]
mod output;
#[path = "../src/stream/steps.rs"]
mod steps;
#[path = "../src/stream/send_slot.rs"]
mod send_slot;
#[path = "../src/stream/session_steps.rs"]
mod session_steps;
#[path = "../src/stream/window.rs"]
mod window;
use send_slot::*;
fn main() {}

verus! {
// Bytes are the backing buffer on completion. Only the read operation can
// change them; on a nonempty window that operation is never polled.
async fn async_feed<C: session_steps::Packets<F>, F, E, R: Future<Output=Result<usize,E>>>(
    mut conn:C, mut failure:Option<F>, mut window:window::Window, bytes:&[u8], read:R,
)
    requires window.start <= window.end <= bytes.len(), 0 < bytes.len() <= window::INPUT,
        read.obeys_future_laws(), read@.is_ok() ==> read@->Ok_0 <= bytes.len(),
{
    let ghost before = window;
    match window.fill_window(read).await {
        Err(e) => { assert(window == before && read@ == Err(e)); },
        Ok(()) => {
            let input = window.input(bytes);
            assert(input@ == if before.start < before.end { window::unread(before,bytes@) }
                else { bytes@.take(read@->Ok_0 as int) });
            let (n,failed) = session_steps::feed(&mut conn,&mut failure,input);
            window.consume(n);
            window.replacement(bytes.len(), false);
            assert(input@ =~= input@.take(n as int) + window::unread(window,bytes@));
            assert(failed == failure.is_some());
        },
    }
}

// One induction step from any previous packet history. A writer can acquire
// the sender between the session unlock and report, so its state is arbitrary.
fn packet_and_poll<C:session_steps::Packets<F>,F:session_steps::Error<E>,E,G:Gate>(
    mut conn:C, mut failure:Option<F>, closed:bool, read:Option<Result<usize,E>>,
    mut window:window::Window, bytes:&[u8], mut gate:G,
)
    requires window.start <= window.end <= bytes.len(), 0 < bytes.len() <= window::INPUT,
        clean(state(gate)), !locked(gate),
{
    let ghost previous = failure;
    let ghost slot = state(gate);
    let ghost events = log(gate);
    let offered = window.input(bytes);
    let (n, failed) = session_steps::feed(&mut conn,&mut failure,offered);
    window.consume(n);
    window.replacement(bytes.len(), false);
    assert(window::unread(window,bytes@) =~= offered@.skip(n as int));
    report(&mut gate,failed);
    let next = session_steps::take(read,&failure);
    let write = session_steps::writable::<F,E>(&failure,closed);
    assert(previous.is_some() ==> failed);
    assert(read.is_some() ==> next == read);
    if failed {
        assert(write.is_err());
        assert(read.is_none() ==> next == Some(Err(write.unwrap_err())));
        assert(slot.available.is_none() ==> state(gate).notify && log(gate) == events.push(Event::Unlock));
        assert(slot.available.is_some() ==> log(gate) =~=
            events.push(Event::Unlock).push(Event::Notify(listeners(slot.available.unwrap()))));
    } else {
        assert(next == read && write.is_err() == closed && log(gate) == events);
    }
}

// Compose the three calls of push. Project the loan through its Batch for
// records. Other polls can change both obligations before Drop reacquires.
fn push<G:Gate,C:output::Queue>(mut entry:G, w:&G::Waiter, mut exit:G, session:Option<&C>)
    where G::Sender: output::Records,
    requires !locked(entry), clean(state(entry)), !locked(exit), state(exit).available.is_none(),
        state(entry).available.is_some() ==> output::intact(state(entry).available.unwrap()),
        state(entry).available.is_none() && recheck(entry).available.is_some() ==>
            output::intact(recheck(entry).available.unwrap()),
{
    let ghost before = state(exit);
    let ghost events = log(exit);
    let ghost initial = state(entry);
    let ghost prior = log(entry);
    let slot = entry.lock();
    if let Some(conn) = session {
        if skip_push(slot,conn) {
            entry.unlock();
            assert(!locked(entry) && state(entry) == initial && log(entry) == prior.push(Event::Unlock));
            assert(initial.available.is_some() && idle(initial.available.unwrap()));
            assert(initial.waiting.is_none() && !initial.notify && output::queued(*conn).len() == 0);
            return;
        }
    }
    let sender = slot.probe();
    let mut held = finish_acquire(&mut entry,w,sender);
    assert(!locked(entry));
    if let Some(batch) = &mut held {
        let ghost accepted = output::accepted(*batch);
        let ready = output::records(batch);
        let ghost after = *batch;
        release(&mut exit,&mut held);
        assert(!locked(exit) && held.is_none() && state(exit).available == Some(after));
        assert(output::intact(after) && output::accepted(after) == accepted);
        assert(!ready ==> !output::idle(after));
        assert(log(exit) == events.push(Event::Unlock) + delivery(before.waiting,
            if before.notify { Some(listeners(after)) } else { None }));
    } else {
        assert(state(entry).waiting == Some(*w) && state(entry).available.is_none());
    }
}

// A miss at probe is a stutter. The retry can be arbitrarily late, even
// after the other side has returned and borrowed the sender again.
enum Action<W> { Probe, Retry(W), Failure, Return, Cancel }

spec fn one<S,W>(slot: SendSlot<S,(bool,W)>, rx: Option<S>, tx: Option<S>, sender: S) -> bool {
    &&& clean(slot)
    &&& (slot.available.is_some() as int) + (rx.is_some() as int) + (tx.is_some() as int) == 1
    &&& slot.available.is_some() ==> slot.available == Some(sender)
    &&& rx.is_some() ==> rx == Some(sender)
    &&& tx.is_some() ==> tx == Some(sender)
    &&& slot.waiting.is_some() ==> (slot.waiting.unwrap().0 == tx.is_some())
}

fn interleave<S: SendState,W>(sender: S, mut trace: Vec<(bool,Action<W>)>) {
    let mut slot = SendSlot::<S,(bool,W)>::new(sender);
    let mut rx = None;
    let mut tx = None;
    let ghost mut registered = 0int;
    let ghost mut retired = 0int;
    let ghost mut wakes = 0int;
    let ghost mut failures = 0int;
    let ghost mut broadcasts = 0int;
    while trace.len() != 0
        invariant one(slot,rx,tx,sender),
            registered == retired + wakes + (slot.waiting.is_some() as int),
            failures == broadcasts + (slot.notify as int),
        decreases trace.len(),
    {
        let (reader, action) = trace.pop().unwrap();
        let held = if reader { &mut rx } else { &mut tx };
        let ghost before = slot;
        match action {
            Action::Probe => if held.is_none() {
                *held = slot.probe();
                assert(slot.waiting == before.waiting);
            },
            Action::Retry(w) => if held.is_none() {
                let (loan, unused) = slot.claim_or_wait((reader,w));
                *held = loan;
                if held.is_none() {
                    assert(slot.waiting == Some((reader,w)));
                    assert(unused == before.waiting);
                    proof {
                        registered = registered + 1;
                        retired = retired + (unused.is_some() as int);
                    }
                } else {
                    assert(unused == Some((reader,w)));
                }
            },
            Action::Failure => {
                let request = slot.fail();
                assert(request.is_some() == before.available.is_some());
                assert(request.is_some() ==> request == Some(listeners(sender)));
                proof {
                    // Repeated reports of the same sticky failure coalesce.
                    failures = failures + (!before.notify as int);
                    broadcasts = broadcasts + (request.is_some() as int);
                }
            },
            Action::Return | Action::Cancel => if held.is_some() {
                let (waiter, request) = slot.restore(held);
                assert(slot.available == Some(sender) && held.is_none());
                assert(waiter == before.waiting);
                assert(waiter.is_some() ==> waiter.unwrap().0 != reader);
                assert(request == if before.notify { Some(listeners(sender)) } else { None });
                proof {
                    wakes = wakes + (waiter.is_some() as int);
                    broadcasts = broadcasts + (request.is_some() as int);
                }
            },
        }
    }
    // No loan survives the last poll, including a cancelled operation.
    if rx.is_some() {
        let (w,n) = slot.restore(&mut rx);
        proof { wakes = wakes + (w.is_some() as int); broadcasts = broadcasts + (n.is_some() as int); }
    } else if tx.is_some() {
        let (w,n) = slot.restore(&mut tx);
        proof { wakes = wakes + (w.is_some() as int); broadcasts = broadcasts + (n.is_some() as int); }
    }
    assert(slot.available == Some(sender) && rx.is_none() && tx.is_none());
    assert(failures == broadcasts && registered == retired + wakes);
    if slot.extractable() {
        let original = slot.extract();
        assert(original == sender && idle(original));
    } else {
        assert(!idle(sender));
    }
}
}
