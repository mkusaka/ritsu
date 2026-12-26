use vstd::prelude::*;

verus! {

// Each integer identifies a payload. The counters record successful events,
// so a second take of an identical value would still break conservation.
struct State {
    open: bool,
    full: bool,
    payload: int,
    commits: nat,
    takes: nat,
    discards: nat,
}

enum Event {
    Publish(int),
    Take(int),
    Abandon,
    Close,
    Stutter,
}

spec fn initial(s: State) -> bool {
    &&& s.open && !s.full
    &&& s.commits == 0 && s.takes == 0 && s.discards == 0
}

spec fn valid(s: State) -> bool {
    &&& s.commits <= 1
    &&& s.commits == s.takes + s.discards + (if s.full { 1nat } else { 0nat })
    &&& (s.open ==> s.commits == 0)
    &&& (s.full ==> !s.open)
}

spec fn step(s: State, e: Event, t: State) -> bool {
    match e {
        Event::Publish(v) => s.open && t == (State {
            open: false, full: true, payload: v, commits: s.commits + 1, ..s
        }),
        Event::Take(v) => s.full && v == s.payload && t == (State {
            full: false, takes: s.takes + 1, ..s
        }),
        Event::Abandon => s.open && t == (State { open: false, ..s }),
        Event::Close => t == (State {
            open: false, full: false,
            discards: s.discards + (if s.full { 1nat } else { 0nat }), ..s
        }),
        Event::Stutter => t == s,
    }
}

proof fn base(s: State)
    requires initial(s),
    ensures valid(s),
{}

proof fn inductive(s: State, e: Event, t: State)
    requires valid(s), step(s, e, t),
    ensures
        valid(t),
        t.takes <= 1,
        t.discards <= 1,
        s.commits > 0 ==> t.payload == s.payload,
        !s.open && !s.full ==> t == s,
{
    match e {
        Event::Publish(_) => {},
        Event::Take(_) => {},
        Event::Abandon => {},
        Event::Close => {},
        Event::Stutter => {},
    }
}

} // verus!

fn main() {}
