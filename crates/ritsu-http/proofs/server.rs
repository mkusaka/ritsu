#[path = "../src/server_steps.rs"]
mod steps;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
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
    Conclude { clean: bool, gone: bool, unflushed: bool },
    Decode(Option<u64>),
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
            (None, Call::InterruptedWrite) => { next = None; broken = true; },
            (None, Call::Conclude { clean, gone, unflushed }) => {
                let result = sending.conclude(gone, broken, unflushed, clean, keep, budget);
                if !matches!(result, Next::Drain(_)) { break; }
                assert(clean && !gone && !broken && !unflushed && !retired && finals == admitted);
                proof { flushed = true; }
                next = Some(result);
            },
            (Some(Next::Drain(left)), Call::Decode(data)) => {
                let result = drain(left, data);
                if matches!(result, Next::Close | Next::Stop) { break; }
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
