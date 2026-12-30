//! Admission for a single HTTP/1.1 exchange. A head alone never certifies reuse.
#[cfg(verus_only)]
use vstd::prelude::*;

#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Phase {
    Fresh,
    Waiting,
    Answered,
    Closed,
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Event {
    Begin,
    Head(bool),
    Fail,
}

#[cfg_attr(verus_only, verus_spec(next => ensures
    match event {
        Event::Begin => if phase == Phase::Fresh || phase == Phase::Answered {
            next == Phase::Waiting
        } else { next == Phase::Closed },
        Event::Head(keep) => if phase == Phase::Waiting && keep {
            next == Phase::Answered
        } else { next == Phase::Closed },
        Event::Fail => next == Phase::Closed,
    },
    phase == Phase::Closed ==> next == Phase::Closed,
    next == Phase::Answered ==> phase == Phase::Waiting && event == Event::Head(true),
))]
pub(super) fn advance(phase: Phase, event: Event) -> Phase {
    match (phase, event) {
        (Phase::Fresh | Phase::Answered, Event::Begin) => Phase::Waiting,
        (Phase::Waiting, Event::Head(true)) => Phase::Answered,
        _ => Phase::Closed,
    }
}

#[cfg_attr(verus_only, verus_spec(ok => ensures
    ok == ((phase == Phase::Fresh || phase == Phase::Answered)
        && (sent && !unflushed) && (done && empty)),
))]
pub(super) fn clean(phase: Phase, sent: bool, unflushed: bool, done: bool, empty: bool) -> bool {
    matches!(phase, Phase::Fresh | Phase::Answered) && sent && !unflushed && done && empty
}

/// Only `now`'s unconstrained poll can supply this observation. A budgeted
/// poll could also return None without ever attempting the read.
#[cfg_attr(verus_only, verus_spec(out => ensures
    !out <==> empty && read == None::<Result<usize,E>>,
))]
pub(super) fn stale<E>(empty: bool, read: Option<Result<usize, E>>) -> bool {
    !empty || read.is_some()
}
