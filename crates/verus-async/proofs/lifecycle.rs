// Run with: verus crates/verus-async/proofs/lifecycle.rs
use vstd::prelude::*;

include!("../src/machine.rs");
define_machine!(verus, [open spec]);

verus! {
    spec fn in_poll(s: State) -> bool {
        s == State::Running || s == State::Notified || s == State::Cancelling
    }

    proof fn lifecycle(s: State, e: Event)
        ensures
            (step(s, e).1 == Effect::Poll) <==> (s == State::Queued && e == Event::Begin),
            in_poll(s) && e != Event::Pending && e != Event::Ready ==>
                in_poll(step(s, e).0) && step(s, e).1 == Effect::None,
            (step(s, e).1 == Effect::Enqueue) <==>
                (s == State::Idle && e == Event::Wake
                    || s == State::Notified && e == Event::Pending),
            (step(s, e).1 == Effect::Drop || step(s, e).1 == Effect::Complete) <==>
                (s != State::Terminal && step(s, e).0 == State::Terminal),
            s == State::Terminal ==> step(s, e) == (State::Terminal, Effect::None),
    {}

    proof fn wake_during_poll(s: State)
        requires s == State::Running || s == State::Notified,
        ensures
            step(s, Event::Wake) == (State::Notified, Effect::None),
            step(step(s, Event::Wake).0, Event::Pending) == (State::Queued, Effect::Enqueue),
    {}

    proof fn deferred_cancel(s: State)
        requires in_poll(s),
        ensures
            step(s, Event::Cancel) == (State::Cancelling, Effect::None),
            step(step(s, Event::Cancel).0, Event::Pending) == (State::Terminal, Effect::Drop),
            step(step(s, Event::Cancel).0, Event::Ready) == (State::Terminal, Effect::Complete),
    {}
}

fn main() {}
