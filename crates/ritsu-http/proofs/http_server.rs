#[path = "../src/server_steps.rs"]
mod steps;
#[path = "../src/transport_steps.rs"]
mod transport_steps;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
// Each count is a reported positive prefix of the outstanding slices.
// Starting with a sent prefix allows a cancelled interim to be resumed.
// Stopping at any earlier poll or before flush leaves admission poisoned.
fn output(mut head: Vec<u8>, mut sent: usize, tail: &[u8], counts: &[usize], flushed: bool)
    -> (complete: bool)
    requires sent <= head.len(),
{
    let ghost initial = sent;
    let ghost bytes = head@ + tail@;
    let ghost mut written = head@.take(sent as int);
    let mut broken = false;
    let allowed = transport_steps::begin_send(&mut broken);
    assert(allowed);
    let mut pos = 0usize;
    let mut i = 0usize;
    while sent < head.len() || pos < tail.len()
        invariant i <= counts.len(), initial <= sent <= head.len(), pos <= tail.len(), broken,
            bytes == head@ + tail@, pos > 0 ==> sent == head.len(),
            written == bytes.take(sent + pos), written.len() == sent + pos,
        decreases counts.len() - i,
    {
        if i == counts.len() {
            let retry = transport_steps::begin_send(&mut broken);
            assert(!retry);
            let gate = Sending::Complete.conclude(false, broken, false, true, true, 0);
            assert(gate == Next::Stop);
            return false;
        }
        let n = counts[i];
        if n == 0 || n > (head.len()-sent).saturating_add(tail.len()-pos) { return false; }
        let ghost pending = head@.skip(sent as int) + tail@.skip(pos as int);
        assert(pending =~= bytes.skip(sent+pos));
        if pos < tail.len() {
            let len = head.len() - sent;
            pos += transport_steps::advance(&mut sent, len, n);
        } else {
            let spill = transport_steps::advance(&mut sent, n, n);
            assert(spill == 0);
        }
        proof {
            written = written + pending.take(n as int);
            assert(written =~= bytes.take(sent + pos));
        }
        i += 1;
    }
    assert(written =~= bytes);
    transport_steps::sent_all(&mut sent, &mut head);
    transport_steps::after_flush(&mut broken, flushed);
    let gate = Sending::Complete.conclude(false, broken, !flushed, true, true, 0);
    assert(gate == Next::Stop);
    if !flushed { return false; }
    broken = false;
    let gate = Sending::Complete.conclude(false, broken, false, true, true, 0);
    assert(gate == Next::Drain(0) && sent == 0 && head.len() == 0);
    true
}

// Each Exchange owns one settlement. Any number of checks can precede
// it; after collection even a late notification cannot duplicate a core.
fn handoff<T>(value: Slot<T>, mut checks: usize) -> (out: Slot<T>)
    requires value != Slot::Lent,
    ensures out == value,
{
    let mut slot = Slot::Lent;
    while checks != 0
        invariant slot == Slot::Lent,
        decreases checks,
    {
        let early = slot.collect();
        assert(early == Slot::Lent);
        checks -= 1;
    }
    slot.settle(value);
    let result = slot.collect();
    let late = slot.collect();
    assert(late == Slot::Lent);
    result
}

// Inputs to successive synchronous calls. A cancelled connection, failed
// decoder or taken stream ends the prefix. A dropped read may resume.
#[derive(Clone, Copy)]
enum Call {
    Admit { connect: bool, unknown: bool, head: bool, expect: bool, persistent: bool },
    Read(bool),
    Begin { code: u16, length: Option<u64>, modern: bool, streamed: bool,
            shutdown: bool, young: bool, remaining: u64, encoded: bool },
    Write(u64),
    Finish,
    Switch(bool, bool),
    Reject,
    InterruptedWrite,
    InterimFlush(bool),
    Conclude { clean: bool, gone: bool, unflushed: bool },
    Decode(Option<u64>, bool),
}

// Cuts before and after every handler call, including repeated, rejected
// and out-of-phase calls. A successful in-memory send is Begin, Write,
// Finish without an intervening handler call. A failed one poisons output.
fn connection(calls: &[Call], budget: u64) -> (counts: (usize, usize))
    ensures counts.1 <= counts.0 <= counts.1 + 1,
{
    let mut admitted = 0usize;
    let mut finals = 0usize;
    let mut sending = Sending::Complete;
    let mut head = false;
    let mut expect = false;
    let mut keep = false;
    let mut broken = false;
    let mut next = Some(Next::Reuse);
    let mut i = 0usize;
    let ghost mut interim = false;
    let ghost mut suppressed = false;
    let ghost mut retired = false;
    let ghost mut ended = true;
    let ghost mut flushed = true;
    let ghost mut drained = 0int;
    let ghost mut declared = None::<u64>;
    let ghost mut written = 0int;
    while i < calls.len()
        invariant
            i <= calls.len(), finals <= admitted <= i, admitted <= finals + 1,
            (admitted != finals) == (sending == Sending::NotStarted),
            interim ==> !expect,
            suppressed ==> sending == Sending::Discard || sending == Sending::Complete,
            retired ==> !keep,
            next.is_none() ==> drained == 0,
            sending == Sending::NotStarted ==> written == 0,
            declared.is_some() ==> sending is Fixed || sending == Sending::Complete,
            match sending {
                Sending::Fixed(n) => declared.is_some() && written + n == declared.unwrap(),
                Sending::Complete => declared.is_some() ==> written == declared.unwrap(),
                _ => true,
            },
            next.is_some() ==> sending == Sending::Complete && !broken && !retired && flushed,
            next == Some(Next::Reuse) ==> ended && drained <= budget,
            match next {
                Some(Next::Drain(left)) => drained + left == budget,
                Some(Next::Reuse) | None => true,
                _ => false,
            },
        decreases calls.len() - i,
    {
        let call = calls[i];
        i += 1;
        match (next, call) {
            (Some(Next::Reuse), Call::Admit { connect, unknown, head: h, expect: e, persistent }) => {
                if !matches!(route(connect, unknown), Route::Handle) { break; }
                assert(!connect && !unknown);
                assert(finals == admitted && flushed && ended && drained <= budget);
                admitted += 1;
                next = None;
                sending = Sending::NotStarted;
                head = h;
                expect = e;
                keep = persistent;
                proof {
                    interim = false; suppressed = false; declared = None;
                    written = 0; ended = false; flushed = false; drained = 0;
                }
            },
            (None, Call::Read(empty)) => {
                if let Ok(true) = sending.permission(&mut expect, empty) {
                    assert(!interim && empty && finals < admitted);
                    proof { interim = true; }
                }
                next = None;
            },
            (None, Call::Begin { code, length, modern, streamed, shutdown, young, remaining, encoded }) => {
                next = None;
                if let Ok(plan) = sending.plan(code, length, modern) {
                    if encoded {
                        assert(finals + 1 == admitted && code >= 200);
                        finals += 1;
                        keep = eligible(keep, expect, shutdown, young, streamed, remaining, budget)
                            && !matches!(plan, Sending::UntilClose);
                        sending = plan.payload(head);
                        proof {
                            retired = retired || shutdown || !young || expect || plan == Sending::UntilClose;
                            suppressed = head || code == 204 || code == 304;
                            declared = if suppressed { None } else { length };
                        }
                    }
                }
            },
            (None, Call::Write(n)) => {
                next = None;
                if let Ok(action) = sending.debit(n) {
                    assert(finals == admitted && (!suppressed || action == Write::Skip));
                    if !matches!(action, Write::Skip) {
                        proof { written = written + n; }
                    }
                }
            },
            (None, Call::Finish) => {
                next = None;
                if let Ok(chunk) = sending.finish() {
                    assert(!suppressed || !chunk);
                    sending = Sending::Complete;
                }
            },
            (None, Call::Switch(offered, done)) => {
                if let Ok(plan) = sending.switch(offered, done) {
                    assert(offered && done && plan == Sending::UntilClose && finals < admitted);
                }
                break;
            },
            (None, Call::Reject) => {
                next = None;
                keep = false;
                proof { retired = true; }
            },
            (None, Call::InterimFlush(success)) => {
                next = None;
                transport_steps::after_flush(&mut broken, success);
                assert(!success ==> broken);
            },
            (None, Call::InterruptedWrite) => {
                next = None;
                transport_steps::begin_send(&mut broken);
            },
            (None, Call::Conclude { clean, gone, unflushed }) => {
                let result = sending.conclude(gone, broken, unflushed, clean, keep, budget);
                if !matches!(result, Next::Drain(_)) { break; }
                assert(clean && !gone && !broken && !unflushed && !retired && finals == admitted);
                proof { flushed = true; }
                next = Some(result);
            },
            (Some(Next::Drain(left)), Call::Decode(data, shutdown)) => {
                let result = drain(left, data);
                if !matches!(result, Next::Drain(_)) {
                    if !reuse(matches!(result, Next::Reuse), shutdown) { break; }
                    assert(!shutdown && data.is_none());
                }
                proof {
                    match data { None => ended = true, Some(n) => drained = drained + n as int }
                }
                next = Some(result);
            },
            _ => break,
        }
    }
    (admitted, finals)
}
}
