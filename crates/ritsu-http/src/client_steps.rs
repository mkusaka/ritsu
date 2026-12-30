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

/// A used connection needs a new observation for every attempt.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Idle(());

/// The pool can start an attempt but cannot detach the observation from its borrow.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Checked<T> {
    pub(super) connection: T,
    pub(super) idle: Option<Idle>,
}

impl<T> Checked<T> {
    #[cfg_attr(verus_only, verus_spec(ok => ensures ok == self.idle.is_some()))]
    pub(crate) fn is_idle(&self) -> bool {
        self.idle.is_some()
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.connection == connection,
    out.idle.is_some() == (phase == Phase::Answered && reusable && empty && read.is_none()),
))]
pub(super) fn observe<E, T>(
    phase: Phase,
    reusable: bool,
    empty: bool,
    read: Option<Result<usize, E>>,
    connection: T,
) -> Checked<T> {
    let idle = if matches!(phase, Phase::Answered) && reusable && !stale(empty, read) {
        Some(Idle(()))
    } else {
        None
    };
    Checked { connection, idle }
}

#[cfg_attr(verus_only, verus_spec(ok => ensures
    ok == (reusable && (phase == Phase::Fresh || (phase == Phase::Answered && idle.is_some()))),
))]
pub(super) fn ready(phase: Phase, reusable: bool, idle: Option<Idle>) -> bool {
    reusable
        && match phase {
            Phase::Fresh => true,
            Phase::Answered => idle.is_some(),
            _ => false,
        }
}

/// A failed write is the earlier sign of the same problem.
#[cfg_attr(verus_only, verus_spec(out => ensures
    match write {
        Some((error, closed)) => out.0 == error && out.1 == (!received && closed),
        None => out.0 == read.0 && out.1 == (!received && read.1),
    },
))]
pub(super) fn failure<E>(read: (E, bool), write: Option<(E, bool)>, received: bool) -> (E, bool) {
    let (error, closed) = match write {
        Some(first) => first,
        None => read,
    };
    (error, !received && closed)
}

/// Only `now`'s unconstrained poll can supply this observation. A budgeted
/// poll could also return None without ever attempting the read.
#[cfg_attr(verus_only, verus_spec(out => ensures
    !out <==> empty && read == None::<Result<usize,E>>,
))]
pub(super) fn stale<E>(empty: bool, read: Option<Result<usize, E>>) -> bool {
    !empty || read.is_some()
}
