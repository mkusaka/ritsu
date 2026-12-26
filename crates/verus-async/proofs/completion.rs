// One operation projected out of sim::Driver and the global ID allocator.
use vstd::prelude::*;

verus! {
enum Phase { Unallocated, Foreign, Prepared, InFlight, Reply, Reclaimed }
enum Action { Allocate, AllocateElsewhere, Submit, Cancel, Complete, Release, Quiesce }

struct Slot {
    id: nat,
    next: nat,
    phase: Phase,
    cancelled: bool,
    finishes: nat,
    releases: nat,
}

spec fn held(s: Slot) -> bool {
    s.phase == Phase::Prepared || s.phase == Phase::InFlight
}

spec fn valid(s: Slot) -> bool {
    &&& s.next <= u64::MAX
    &&& (s.phase == Phase::Unallocated <==> s.next <= s.id)
    &&& s.cancelled ==> s.phase == Phase::InFlight ||
        s.phase == Phase::Reply || s.phase == Phase::Reclaimed
    &&& s.finishes <= 1
    &&& s.releases == (if s.phase == Phase::Reclaimed { 1nat } else { 0nat })
    &&& s.phase == Phase::Reply ==> s.finishes == 1
    &&& s.finishes == 1 ==> s.phase == Phase::Reply || s.phase == Phase::Reclaimed
}

spec fn allocate(s: Slot, local: bool) -> Slot {
    if s.next == u64::MAX {
        s // failed checked increment, before insertion
    } else {
        Slot {
            next: s.next + 1,
            phase: if s.next != s.id { s.phase }
                else if local { Phase::Prepared } else { Phase::Foreign },
            ..s
        }
    }
}

spec fn finish(s: Slot) -> Slot {
    Slot { phase: Phase::Reply, finishes: s.finishes + 1, ..s }
}

// Release consumes the reply by transfer to the caller or by disposal.
// Quiesce represents teardown after all driver access to the buffer has ended.
spec fn apply(s: Slot, a: Action, target: nat) -> Slot {
    match a {
        Action::Allocate => allocate(s, true),
        Action::AllocateElsewhere => allocate(s, false),
        Action::Submit if target == s.id && s.phase == Phase::Prepared =>
            Slot { phase: Phase::InFlight, ..s },
        Action::Cancel if target == s.id && held(s) && !s.cancelled => {
            let t = Slot { cancelled: true, ..s };
            if s.phase == Phase::Prepared { finish(t) } else { t }
        },
        Action::Complete if target == s.id && s.phase == Phase::InFlight => finish(s),
        Action::Release if target == s.id && s.phase == Phase::Reply =>
            Slot { phase: Phase::Reclaimed, releases: s.releases + 1, ..s },
        Action::Quiesce if held(s) =>
            Slot { phase: Phase::Reclaimed, releases: s.releases + 1, ..s },
        _ => s,
    }
}

proof fn initial(id: nat)
    ensures valid(Slot {
        id, next: 0, phase: Phase::Unallocated, cancelled: false, finishes: 0, releases: 0,
    }),
{}

proof fn conservation(s: Slot, a: Action, target: nat, t: Slot)
    requires valid(s), t == apply(s, a, target),
    ensures
        valid(t), t.id == s.id, t.next >= s.next,
        s.finishes <= t.finishes <= 1, s.releases <= t.releases <= 1,
        s.cancelled ==> t.cancelled,
        t.finishes > s.finishes ==> held(s) && t.phase == Phase::Reply,
        t.releases > s.releases ==> s.phase == Phase::Reply || (held(s) && a == Action::Quiesce),
        s.phase == Phase::InFlight && a != Action::Quiesce && a != Action::Complete
            ==> t.phase == Phase::InFlight,
        s.phase == Phase::Foreign || s.phase == Phase::Reclaimed ==> t.phase == s.phase,
        s.phase == Phase::Reply ==> t.phase == Phase::Reply || t.phase == Phase::Reclaimed,
{}

proof fn fresh_allocation(s: Slot, local: bool)
    requires valid(s),
    ensures ({
        let t = allocate(s, local);
        &&& s.next == u64::MAX ==> t == s
        &&& s.next < u64::MAX ==> t.next == s.next + 1
        &&& s.id == s.next && s.next < u64::MAX ==> {
            &&& s.phase == Phase::Unallocated
            &&& t.phase == (if local { Phase::Prepared } else { Phase::Foreign })
            &&& t.next > s.id
        }
        &&& s.phase != Phase::Unallocated ==> t.phase == s.phase
    }),
{}

proof fn quiescent_teardown(s: Slot)
    requires valid(s), held(s),
    ensures ({
        let t = apply(s, Action::Quiesce, s.id);
        &&& t.phase == Phase::Reclaimed && t.releases == 1 && t.finishes == 0
        &&& apply(t, Action::Complete, s.id) == t
    }),
{}

proof fn stale_or_wrong_id(s: Slot, a: Action, target: nat)
    requires
        a == Action::Submit || a == Action::Cancel || a == Action::Complete,
        !held(s) || target != s.id,
    ensures apply(s, a, target) == s,
{}

proof fn cancel_before_submit(s: Slot)
    requires valid(s), s.phase == Phase::Prepared,
    ensures ({
        let t = apply(s, Action::Cancel, s.id);
        &&& t.cancelled
        &&& t.phase == Phase::Reply
        &&& t.finishes == 1
        &&& apply(t, Action::Submit, s.id) == t
    }),
{}

proof fn cancellation_race(s: Slot)
    requires valid(s), s.phase == Phase::InFlight, !s.cancelled,
    ensures ({
        let cancel = apply(s, Action::Cancel, s.id);
        let first = apply(cancel, Action::Complete, s.id);
        let last = apply(s, Action::Complete, s.id);
        &&& cancel.phase == Phase::InFlight && cancel.finishes == 0 && cancel.releases == 0
        &&& apply(cancel, Action::Cancel, s.id) == cancel
        &&& first.phase == Phase::Reply && first.finishes == 1 && first.cancelled
        &&& last.phase == Phase::Reply && last.finishes == 1 && !last.cancelled
        &&& apply(last, Action::Cancel, s.id) == last
        &&& apply(first, Action::Complete, s.id) == first
    }),
{}

proof fn reclaim_reply(s: Slot)
    requires valid(s), s.phase == Phase::Reply,
    ensures ({
        let t = apply(s, Action::Release, s.id);
        &&& t.phase == Phase::Reclaimed && t.releases == 1
        &&& apply(t, Action::Release, s.id) == t
    }),
{}
}

fn main() {}
