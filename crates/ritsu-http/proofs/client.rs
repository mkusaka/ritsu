#[path = "../src/client_steps.rs"]
mod steps;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
// Count starts and persistent answers independently of the phase machine.
spec fn pending(events: Seq<Event>) -> int
    decreases events.len(),
{
    if events.len() == 0 { 0 } else {
        pending(events.drop_last()) + match events.last() {
            Event::Begin => 1,
            Event::Head(true) => -1,
            _ => 0,
        }
    }
}

// Any prefix may be the cancellation point. A malformed trace retires the
// connection permanently; otherwise at most one request awaits a head.
fn prefix(events: &[Event], sent: bool, unflushed: bool, done: bool, empty: bool) -> (ok: bool)
    ensures ok ==> pending(events@) == 0 && sent && !unflushed && done && empty,
{
    let mut phase = Phase::Fresh;
    let mut i = 0;
    while i < events.len()
        invariant
            i <= events.len(),
            phase != Phase::Closed ==> pending(events@.take(i as int)) ==
                (if phase == Phase::Waiting { 1int } else { 0int }),
        decreases events.len() - i,
    {
        let event = events[i];
        proof {
            let prefix = events@.take(i + 1);
            assert(prefix.drop_last() =~= events@.take(i as int));
            assert(prefix.last() == event);
        }
        phase = advance(phase, event);
        i += 1;
    }
    assert(events@.take(i as int) =~= events@);
    clean(phase, sent, unflushed, done, empty)
}

// A used connection must pass both the return gate and the one-poll probe.
// None is Pending from an unconstrained fill, not a budgeted poll.
fn checkout<E>(sent: bool, unflushed: bool, done: bool, before: bool, after: bool,
    read: Option<Result<usize,E>>) -> (next: Phase)
    ensures
        (next == Phase::Waiting) <==> sent && !unflushed && done && before && after && read.is_none(),
        (next == Phase::Closed) <==> sent && !unflushed && done && before && (!after || read.is_some()),
{
    if !clean(Phase::Answered,sent,unflushed,done,before) {
        Phase::Answered
    } else if stale(after,read) {
        advance(Phase::Answered,Event::Fail)
    } else {
        advance(Phase::Answered,Event::Begin)
    }
}

// Arbitrary observations, including a previous decoder still reporting done.
fn admission(phase: Phase, event: Event, sent: bool, unflushed: bool, done: bool, empty: bool)
    -> (ok: bool)
    ensures
        ok <==> phase == Phase::Waiting && event == Event::Head(true)
            && sent && !unflushed && done && empty,
{
    clean(advance(phase, event), sent, unflushed, done, empty)
}
}
