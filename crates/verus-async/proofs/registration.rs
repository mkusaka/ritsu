//! Abstract handshake for a single poller and a single completion.
//! A wake obligation persists until delivered or the receiver stops waiting.
use vstd::prelude::*;

verus! {
enum Phase { Idle, Checking, Waiting, Done }
struct Handshake {
    phase: Phase,
    registered: bool,
    resolved: bool,
    notified: bool,
    owed: bool,
    in_flight: bool,
}

spec fn valid(s: Handshake) -> bool {
    &&& (s.owed || s.in_flight) ==> s.resolved
    &&& !(s.owed && s.in_flight)
    &&& s.phase == Phase::Waiting ==> s.registered || s.in_flight || s.notified
    &&& (s.phase == Phase::Checking || s.phase == Phase::Waiting)
          && !s.registered ==> s.resolved && (s.in_flight || s.notified)
    &&& s.resolved && s.phase == Phase::Waiting ==> s.owed || s.in_flight || s.notified
}

spec fn transition(s: Handshake, t: Handshake) -> bool {
    // A new poll consumes previous notifications and replaces the waker.
    ||| ((s.phase == Phase::Idle || s.phase == Phase::Waiting)
         && t == (Handshake { phase: Phase::Checking, registered: true, notified: false, ..s }))
    ||| (s.phase == Phase::Checking && !s.resolved
         && t == (Handshake { phase: Phase::Waiting, ..s }))
    ||| (s.phase == Phase::Checking && s.resolved
         && t == (Handshake { phase: Phase::Done, registered: false, ..s }))
    // Publish or abandon, then separately take and wake the waiter.
    ||| (!s.resolved && t == (Handshake { resolved: true, owed: true, ..s }))
    ||| (s.owed && t == (Handshake {
         owed: false, registered: false, in_flight: s.registered, ..s }))
    ||| (s.in_flight && t == (Handshake { in_flight: false, notified: true, ..s }))
    ||| (t == (Handshake { phase: Phase::Done, registered: false, ..s }))
}

proof fn initial()
    ensures valid(Handshake { phase: Phase::Idle, registered: false,
        resolved: false, notified: false, in_flight: false, owed: false }),
{}

proof fn preservation(s: Handshake, t: Handshake)
    requires valid(s), transition(s,t),
    ensures valid(t),
        t.phase == Phase::Waiting && t.resolved && !t.owed && !t.in_flight ==> t.notified,
{}
}
fn main() {}
