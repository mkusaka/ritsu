#[path = "../src/client_steps.rs"]
mod steps;
#[path = "../src/transport/observation.rs"]
mod observation;
#[path = "../src/transport_steps.rs"]
mod transport_steps;
#[path = "../../verus-async/proofs/shared/poll.rs"]
mod poll;
use poll::{Outcome, Reason, Sample, Use};
use std::task::Poll;
use steps::*;
use transport_steps::{look, Look};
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

// The source: a pending poll that did not wake the probe has looked and found
// nothing. This is the rule of AsyncRead. A wake during the poll is already committed.
spec fn sample<E>(p: (Poll<Result<usize,E>>, bool)) -> Sample<()> {
    match p.0 {
        Poll::Ready(Ok(_)) => Sample::Input,
        Poll::Ready(Err(_)) => Sample::Failed,
        Poll::Pending => if p.1 { Sample::Pending(Reason::Interrupted, Some(())) } else { Sample::ConfirmedEmpty },
    }
}
spec fn report<E>(read: Look<Result<usize,E>>) -> Outcome {
    match read {
        Look::Done(Ok(_)) => Outcome::Input,
        Look::Empty => Outcome::Empty,
        _ => Outcome::Unknown,
    }
}

// A used connection must pass both the return gate and the probe. The environment
// may interrupt any number of its polls, in any order. The last element is polled first.
fn checkout<E,T>(connection:T, sent: bool, unflushed: bool, done: bool, before: bool, after: bool,
    mut polls: Vec<(Poll<Result<usize,E>>, bool)>) -> (next: Phase)
    ensures
        next == Phase::Waiting ==> sent && !unflushed && done && before && after
            && exists|i:int| 0 <= i < polls.len() && sample(#[trigger] polls[i]) == Sample::<()>::ConfirmedEmpty,
        // An ordinary idle connection is reused.
        sent && !unflushed && done && before && after && polls.len() > 0
            && sample(polls[polls.len() - 1]) == Sample::<()>::ConfirmedEmpty ==> next == Phase::Waiting,
{
    let phase = Phase::Answered;
    let reusable = clean(phase, sent, unflushed, done, before);
    if !reusable { return phase; }
    let ghost all = polls@;
    let ghost mut last = Sample::Pending(Reason::Interrupted, Some(()));
    let mut read = Look::Unknown;
    while polls.len() != 0 && matches!(read, Look::Unknown)
        invariant
            polls.len() <= all.len(), polls@ == all.take(polls.len() as int),
            poll::checked((), last, report(read)),
            polls.len() == all.len() ==> read is Unknown,
            polls.len() < all.len() ==> last == sample(all[polls.len() as int]),
            polls.len() < all.len() && sample(all.last()) == Sample::<()>::ConfirmedEmpty ==> read is Empty,
        decreases polls.len(),
    {
        let (poll, woken) = polls.pop().unwrap();
        proof { last = sample((poll, woken)); }
        read = look(poll, woken);
    }
    proof { poll::safety((), last, report(read), Use::Reuse); }
    let checked = observe(phase, reusable, after, read, connection);
    assert(checked.connection == connection);
    assert(checked.idle.is_some() ==> poll::permits(report(read), Use::Reuse));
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
