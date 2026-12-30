#[path = "../src/client_steps.rs"]
mod steps;
#[path = "../src/transport/observation.rs"]
mod observation;
use std::task::Poll;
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
// Start at the Poll returned by the unconstrained fill.
fn checkout<E,T>(connection:T, sent: bool, unflushed: bool, done: bool, before: bool, after: bool,
    poll: Poll<Result<usize,E>>) -> (next: Phase)
    ensures
        (next == Phase::Waiting) <==> sent && !unflushed && done && before && after && poll == Poll::Pending,
        (next == Phase::Closed) <==> sent && !unflushed && done && before && (!after || poll != Poll::Pending),
{
    let phase = Phase::Answered;
    let reusable = clean(phase, sent, unflushed, done, before);
    if !reusable { return phase; }
    let read = match observation::once(poll) {
        Poll::Ready(read) => read,
        Poll::Pending => { assert(false); return phase; },
    };
    let checked = observe(phase, reusable, after, read, connection);
    assert(checked.connection == connection);
    assert(checked.idle.is_some() == (sent && !unflushed && done && before && after && poll == Poll::Pending));
    if !checked.is_idle() { return advance(phase, Event::Fail); }
    if ready(phase, clean(phase, sent, unflushed, done, after), checked.idle) {
        advance(phase, Event::Begin)
    } else {
        phase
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
