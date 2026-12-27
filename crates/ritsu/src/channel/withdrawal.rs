// The callback role is fixed before entering user code. Leave the
// (possibly large) input in its original slot until the last action.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Action<W> {
    Retire(W),
    Wake(W),
    Discard,
}

pub(super) type Plan<W> = (Option<Action<W>>, Option<Action<W>>, Action<W>);

// Direct matches also work with the verifier's Option specification.
#[allow(clippy::manual_map)]
#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures
    out.0 == match old_wake { Some(w) => Some(Action::Retire(w)), None => None },
    out.1 == match forward { Some(w) => Some(Action::Wake(w)), None => None },
    out.2 == Action::Discard,
))]
pub(super) fn plan<W>(old_wake: Option<W>, forward: Option<W>) -> Plan<W> {
    let first = match old_wake {
        Some(w) => Some(Action::Retire(w)),
        None => None,
    };
    let second = match forward {
        Some(w) => Some(Action::Wake(w)),
        None => None,
    };
    (first, second, Action::Discard)
}
