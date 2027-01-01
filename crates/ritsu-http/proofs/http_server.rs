#[path = "../src/server_steps.rs"]
mod steps;
#[path = "../src/transport_steps.rs"]
mod transport_steps;
#[path = "../src/server_wait.rs"]
mod wait;
#[path = "../../verus-async/proofs/shared/poll.rs"]
mod poll;
#[path = "support/hold.rs"]
mod hold;
#[path = "support/look.rs"]
mod source;
use poll::{Reason, Sample, Use};
use source::{report, sample};
use std::task::Poll;
use steps::*;
use transport_steps::{look, Look};
use vstd::prelude::*;
fn main() {}

verus! {
// Duration in nanoseconds, as in the WebSocket wait proof.
type Duration = u128;
struct ServerConfig {
    idle_timeout: Duration, header_timeout: Duration,
    body_timeout: Duration, body_total_timeout: Duration, drain_timeout: Duration, write_timeout: Duration,
    max_connection_age: Duration,
}

// A sample covers only time inside the body wait. A new rate credit
// can extend the rate deadline, never the total one.
fn deadline(c: &ServerConfig, waited: Duration, rate: Duration, begin: Duration, now: Duration)
    requires begin <= now,
{
    let limit = wait::body(c, rate, waited);
    let elapsed = now - begin;
    let mut charged = waited;
    wait::charge(&mut charged, elapsed);
    let next = wait::body(c, rate, charged);
    assert(next <= limit);
    assert(waited + elapsed >= c.body_total_timeout || waited + elapsed >= rate ==> next == 0);
    assert(elapsed < limit ==> waited + elapsed < c.body_total_timeout && waited + elapsed < rate);
}

spec fn arrived<E>(p: (Poll<Result<usize,E>>, bool)) -> bool {
    match p.0 { Poll::Ready(Ok(n)) => n > 0, _ => false }
}

// The last look before the server closes an idle connection, with one element for each
// turn that it gets. The first poll that was not interrupted decides. Without one the
// server closes unanswered, which is the bound of the wait and no evidence of silence.
fn last_look<E: Copy>(polls: &[(Poll<Result<usize,E>>, bool)]) -> (stay: bool)
    ensures
        stay ==> exists|i:int| 0 <= i < polls.len() && arrived(#[trigger] polls[i]),
        !stay ==> (forall|i:int| 0 <= i < polls.len() ==> #[trigger] sample(polls[i]) is Pending)
            || exists|i:int| 0 <= i < polls.len() && match #[trigger] sample(polls[i]) {
                Sample::ConfirmedEmpty | Sample::Failed => true,
                Sample::Input => !arrived(polls[i]),
                _ => false,
            },
        // A request that has arrived is answered, after any number of interruptions.
        forall|k:int| 0 <= k < polls.len() && (forall|i:int| 0 <= i < k ==> #[trigger] sample(polls[i]) is Pending)
            && arrived(#[trigger] polls[k]) ==> stay,
{
    let mut i = 0;
    while i < polls.len()
        invariant
            i <= polls.len(),
            forall|j:int| 0 <= j < i ==> #[trigger] sample(polls[j]) is Pending,
            forall|j:int| 0 <= j < i ==> !arrived(#[trigger] polls[j]),
        decreases polls.len() - i,
    {
        let (poll, woken) = polls[i];
        let ghost seen = sample(polls[i as int]);
        let read = look(poll, woken, true);
        assert(poll::checked((), seen, report(read)));
        proof { poll::safety((), seen, report(read), Use::Idle); }
        let last = match read {
            Look::Done(result) => Some(result),
            Look::Empty(_) => {
                assert(poll::permits(report(read), Use::End) && seen == Sample::<()>::ConfirmedEmpty);
                None
            },
            Look::Unknown => { i += 1; continue; },
        };
        return matches!(wait::arrival(last), wait::Arrival::Scan);
    }
    false
}

// Each count is a reported positive prefix of the outstanding slices.
// Starting with a sent prefix allows a cancelled interim to be resumed.
// Stopping at any earlier poll or before flush leaves admission poisoned.
fn output(mut head: Vec<u8>, mut sent: usize, tail: &[u8], counts: &[usize], flushed: bool,
    broken: &mut bool) -> (receipt: Ghost<Seq<u8>>)
    requires sent <= head.len(),
    ensures !*final(broken) ==> !*old(broken) && flushed && receipt@ == head@ + tail@,
{
    let ghost initial = sent;
    let ghost bytes = head@ + tail@;
    let ghost mut written = head@.take(sent as int);
    if !transport_steps::begin_send(broken) { return Ghost(written); }
    let mut pos = 0usize;
    let mut i = 0usize;
    while sent < head.len() || pos < tail.len()
        invariant i <= counts.len(), initial <= sent <= head.len(), pos <= tail.len(), *broken, !*old(broken),
            bytes == head@ + tail@, pos > 0 ==> sent == head.len(),
            written == bytes.take(sent + pos), written.len() == sent + pos,
        decreases counts.len() - i,
    {
        if i == counts.len() {
            let retry = transport_steps::begin_send(broken);
            assert(!retry);
            return Ghost(written);
        }
        let n = counts[i];
        if n == 0 || n > (head.len()-sent).saturating_add(tail.len()-pos) { return Ghost(written); }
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
    transport_steps::after_flush(broken, flushed);
    let gate = Sending::Complete.conclude(false, *broken, !flushed, true, true, 0);
    assert(gate == Next::Stop && sent == 0 && head.len() == 0);
    let _ = transport_steps::end_send(broken, if flushed { Ok(()) } else { Err(()) });
    Ghost(written)
}

// Each Exchange owns one settlement. Any number of checks can precede
// it; after collection even a late notification cannot duplicate a core.
fn handoff<T>(value: Slot<T>, mut checks: usize) -> (out: Slot<T>)
    requires !matches!(value, Slot::Lent | Slot::Waiting),
    ensures out == value,
{
    let ghost initial = checks;
    let mut slot = Slot::Lent;
    while checks != 0
        invariant matches!(slot, Slot::Lent | Slot::Waiting), checks <= initial,
            (slot == Slot::Waiting) == (checks != initial),
        decreases checks,
    {
        let early = slot.collect();
        assert(matches!(early, Slot::Lent | Slot::Waiting));
        checks -= 1;
    }
    let wake = slot.settle(value);
    assert(wake == (initial != 0));
    let result = slot.collect();
    let late = slot.collect();
    assert(late == Slot::Lent);
    result
}

// Inputs to successive synchronous calls. A cancelled connection, failed
// decoder or taken stream ends the prefix. A dropped read may resume.
#[derive(Clone, Copy)]
enum Call<'a> {
    SplitBlank,
    Admit { connect: bool, unknown: bool, head: bool, expect: bool, persistent: bool },
    Read(bool),
    Begin { code: u16, length: Option<u64>, modern: bool, streamed: bool,
            shutdown: bool, young: bool, remaining: u64, encoded: bool },
    Write(u64),
    Finish,
    Switch(bool, bool),
    Reject,
    Send { queued: &'a [u8], sent: usize, tail: &'a [u8], counts: &'a [usize], flushed: bool },
    InterimFlush(bool),
    Conclude { outcome: Option<Result<(), ()>>, gone: bool, unflushed: bool },
    Decode(Option<u64>, bool),
    DrainTimeout,
}

enum Cursor {
    Head(wait::Head),
    Active(wait::Handler),
    Draining(wait::Drain, u64),
}

// Cuts before and after every handler call, including repeated, rejected
// and out-of-phase calls. A successful in-memory send is Begin, Write,
// Finish without an intervening handler call. A failed one poisons output.
fn connection(calls: &[Call], budget: u64, config: &ServerConfig) -> (counts: (usize, usize))
    ensures counts.1 <= counts.0 <= counts.1 + 1,
{
    let mut admitted = 0usize;
    let mut finals = 0usize;
    let mut sending = Sending::Complete;
    let mut head = false;
    let mut expect = false;
    let mut keep = false;
    let mut broken = false;
    let mut next = Cursor::Head(wait::first());
    let mut i = 0usize;
    let ghost mut interim = false;
    let ghost mut suppressed = false;
    let ghost mut retired = false;
    let ghost mut ended = true;
    let ghost mut flushed = true;
    let ghost mut drained = 0int;
    let ghost mut offered = Seq::<u8>::empty();
    let ghost mut accepted = Seq::<u8>::empty();
    let ghost mut declared = None::<u64>;
    let ghost mut written = 0int;
    while i < calls.len()
        invariant
            i <= calls.len(), finals <= admitted <= i, admitted <= finals + 1,
            (admitted != finals) == (sending == Sending::NotStarted),
            !broken ==> accepted == offered,
            interim ==> !expect,
            suppressed ==> sending == Sending::Discard || sending == Sending::Complete,
            retired ==> !keep,
            next is Active ==> drained == 0,
            sending == Sending::NotStarted ==> written == 0,
            declared.is_some() ==> sending is Fixed || sending == Sending::Complete,
            match sending {
                Sending::Fixed(n) => declared.is_some() && written + n == declared.unwrap(),
                Sending::Complete => declared.is_some() ==> written == declared.unwrap(),
                _ => true,
            },
            !(next is Active) ==> sending == Sending::Complete && !broken && !retired && flushed,
            next is Head ==> ended && drained <= budget,
            match next {
                Cursor::Draining(_, left) => drained + left == budget,
                _ => true,
            },
        decreases calls.len() - i,
    {
        let call = calls[i];
        i += 1;
        match (next, call) {
            (Cursor::Head(permit), Call::SplitBlank) => {
                let (limit, scan) = wait::scan(permit, config);
                let cr = wait::refill(&None::<usize>, true);
                let lf = wait::refill(&None::<usize>, false);
                assert(limit == config.header_timeout && cr && !lf);
                match wait::scanned(scan, Ok::<_, ()>(Ok(None::<usize>)), ()) {
                    Ok(wait::Scanned::Idle(again)) => {
                        let idle = wait::idle(&again, config);
                        assert(idle == config.idle_timeout);
                        next = Cursor::Head(again);
                    },
                    _ => { assert(false); break; },
                }
            },
            (Cursor::Head(permit), Call::Admit { connect, unknown, head: h, expect: e, persistent }) => {
                let idle = wait::idle(&permit, config);
                let (limit, scan) = wait::scan(permit, config);
                let parsed = match wait::scanned(scan, Ok::<_, ()>(Ok(Some(i))), ()) {
                    Ok(wait::Scanned::Parsed(id, parsed)) => { assert(id == i); parsed },
                    _ => { assert(false); break; },
                };
                assert(idle == config.idle_timeout && limit == config.header_timeout);
                let active = match wait::dispatch(parsed, connect, unknown) {
                    Ok(active) => active, Err(_) => break,
                };
                assert(!connect && !unknown);
                assert(finals == admitted && flushed && ended && drained <= budget && accepted == offered);
                admitted += 1;
                next = Cursor::Active(active);
                sending = Sending::NotStarted;
                head = h;
                expect = e;
                keep = persistent;
                proof {
                    interim = false; suppressed = false; declared = None;
                    written = 0; ended = false; flushed = false; drained = 0;
                }
            },
            (Cursor::Active(active), Call::Read(empty)) => {
                if let Ok(true) = sending.permission(&mut expect, empty) {
                    assert(!interim && empty && finals < admitted);
                    proof { interim = true; }
                }
                next = Cursor::Active(active);
            },
            (Cursor::Active(active), Call::Begin { code, length, modern, streamed, shutdown, young, remaining, encoded }) => {
                next = Cursor::Active(active);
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
            (Cursor::Active(active), Call::Write(n)) => {
                next = Cursor::Active(active);
                if let Ok(action) = sending.debit(n) {
                    assert(finals == admitted && (!suppressed || action == Write::Skip));
                    if !matches!(action, Write::Skip) {
                        proof { written = written + n; }
                    }
                }
            },
            (Cursor::Active(active), Call::Finish) => {
                next = Cursor::Active(active);
                if let Ok(chunk) = sending.finish() {
                    assert(!suppressed || !chunk);
                    sending = Sending::Complete;
                }
            },
            (Cursor::Active(active), Call::Switch(offered, done)) => {
                if let Ok(plan) = sending.switch(offered, done) {
                    assert(offered && done && plan == Sending::UntilClose && finals < admitted);
                    let returned = wait::settle(active, None::<usize>);
                    assert(returned.is_none());
                }
                break;
            },
            (Cursor::Active(active), Call::Reject) => {
                next = Cursor::Active(active);
                let mut status = None;
                reject(&mut status, &mut keep, 408u16);
                assert(status == Some(408u16));
                proof { retired = true; }
            },
            (Cursor::Active(active), Call::InterimFlush(success)) => {
                next = Cursor::Active(active);
                transport_steps::after_flush(&mut broken, success);
                assert(!success ==> broken);
            },
            (Cursor::Active(active), Call::Send { queued, sent, tail, counts, flushed: ok }) => {
                if sent > queued.len() { break; }
                next = Cursor::Active(active);
                let limit = wait::write(config);
                assert(limit == config.write_timeout);
                let mut bytes = Vec::new();
                bytes.extend_from_slice(queued);
                let receipt = output(bytes, sent, tail, counts, ok, &mut broken);
                proof {
                    offered = offered + (queued@ + tail@);
                    accepted = accepted + receipt@;
                }
            },
            (Cursor::Active(active), Call::Conclude { outcome, gone, unflushed }) => {
                let returned = wait::settle(active, Some(admitted));
                let settled = match returned {
                    Some((request, settled)) => { assert(request == admitted); settled },
                    None => { assert(false); break; },
                };
                let clean = match wait::complete(settled, failure(outcome, ())) {
                    Ok(clean) => Some(clean),
                    Err(_) => None,
                };
                // A clean return can supply the missing finish, including
                // the terminal chunk on a successful flush.
                match wait::ending(sending, &clean, &mut keep) {
                    wait::Ending::Refuse => { assert(!keep && finals + 1 == admitted); break; },
                    wait::Ending::Finish => {
                        assert(finals == admitted && clean.is_some());
                        if sending.finish().is_err() { break; }
                        sending = Sending::Complete;
                    },
                    wait::Ending::Leave => { assert(clean.is_none()); },
                }
                match wait::conclude(clean, sending, gone, broken, unflushed, keep, budget) {
                    wait::After::Drain(drain, left) => {
                        assert(outcome.is_some() && outcome.unwrap().is_ok());
                        assert(!gone && !broken && !unflushed && !retired && finals == admitted);
                        let limit = wait::drain_limit(&drain, config);
                        assert(limit == config.drain_timeout);
                        proof { flushed = true; }
                        next = Cursor::Draining(drain, left);
                    },
                    _ => break,
                }
            },
            (Cursor::Draining(permit, _), Call::DrainTimeout) => {
                let done = wait::drained::<(), ()>(Err(())).unwrap();
                assert(!done);
                let next = wait::resume(permit, done, false);
                assert(next.is_none());
                break;
            },
            (Cursor::Draining(permit, left), Call::Decode(data, shutdown)) => {
                next = match drain(left, data) {
                    Next::Drain(rest) => Cursor::Draining(permit, rest),
                    result => match wait::resume(permit, matches!(result, Next::Reuse), shutdown) {
                        None => break,
                        Some(head) => {
                            assert(!shutdown && data.is_none());
                            Cursor::Head(head)
                        },
                    },
                };
                proof {
                    match data { None => ended = true, Some(n) => drained = drained + n as int }
                }
            },
            _ => break,
        }
    }
    (admitted, finals)
}
}
