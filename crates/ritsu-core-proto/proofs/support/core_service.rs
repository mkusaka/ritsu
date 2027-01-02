//! Conditional liveness for one admitted room ticket or one driver delivery.
mod progress { include!("role_progress.rs"); }
use progress::Duties;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::{prelude::*, std_specs::btree::{btree_map_wf, btree_set_wf}};
use super::{cut, line, owed, refund, separate};
use std::collections::{BTreeMap, BTreeSet};

verus! {

// `turn` is an actual locked refund or driver delivery, not a designation of
// some step that happened to make progress. Other steps cannot add predecessors.
ghost struct Service { left: nat, turn: bool }

spec fn steps() -> Duties<Service, ()> {
    Duties {
        next: |s:Service,t:Service| t.left <= s.left && (t.turn && s.left > 0 ==> t.left < s.left),
        service: |_:Service,t:Service| t.turn,
        role: |_:Service| (),
        rank: |s:Service| s.left,
    }
}

proof fn eventually_served(model: TempPred<Service>)
    requires model.entails(always(lift_action(steps().next))),
        model.entails(weak_fairness(steps().duty(()))),
    ensures model.entails(lift_state(|_:Service|true).leads_to(always(lift_state(|s:Service|s.left == 0)))),
{
    let d = steps();
    assert forall|s: Service| #[trigger] enabled(d.service)(s) by {
        assert((d.service)(s,Service { left: 0, turn: true }));
    }
    assert(d.valid());
    assert forall|r:()| model.entails(#[trigger] weak_fairness(d.duty(r))) by {
        assert(r == ());
    }
    d.settle(model, |_:Service|true, |s:Service|s.left == 0);
}

fn linked_refund<W>(waiting: &mut BTreeMap<u64, (usize, W)>, served: &mut BTreeSet<u64>,
    free: &mut usize, units: usize, Ghost(ticket): Ghost<u64>) -> Vec<W>
    requires btree_map_wf(old(waiting)), btree_set_wf(old(served)),
        separate(old(waiting)@, old(served)@), old(waiting)@.contains_key(ticket),
        *old(free) + units <= usize::MAX, units > 0,
        forall|k:u64| #[trigger] old(waiting)@.contains_key(k) && k <= ticket ==> old(waiting)@[k].0 == 1,
    ensures (steps().next)(
        Service { left: owed(cut(old(waiting),old(served),*old(free)),ticket).len(), turn: false },
        Service { left: if final(served)@.contains(ticket) { 0 } else {
            owed(cut(final(waiting),final(served),*final(free)),ticket).len()
        }, turn: true }),
{
    let wake = refund(waiting,served,free,units,Ghost(ticket));
    proof {
        assert(owed(cut(old(waiting),old(served),*old(free)),ticket).contains(ticket));
    }
    wake
}

fn linked_arrival<W>(waiting: &mut BTreeMap<u64, (usize, W)>, next: &mut u64,
    units: usize, wake: W, Ghost(ticket): Ghost<u64>)
    requires btree_map_wf(old(waiting)), *old(next) < u64::MAX,
        old(waiting)@.contains_key(ticket),
        forall|k:u64| #[trigger] old(waiting)@.contains_key(k) ==> k < *old(next),
    ensures owed((final(waiting)@, Set::empty(), 0),ticket) ==
        owed((old(waiting)@, Set::empty(), 0),ticket),
{
    let _ = line::join(waiting,next,units,wake);
    proof {
        assert(ticket < *old(next));
        assert(owed((waiting@, Set::empty(), 0),ticket) =~=
            owed((old(waiting)@, Set::empty(), 0),ticket));
    }
}

// These adapters use the timer store and readiness receipt contracts. Enter
// with a live matching report or a due timer eligible at this scan's sample.
// An outstanding callback is counted until its call, not until repoll.
struct Scratch { eligible: bool, owed: bool, called: bool }
struct Driver {}
impl Driver {
    fn collect(&self, s: &mut Scratch, gated: bool)
        requires !gated,
        ensures final(s).owed == (old(s).owed || old(s).eligible),
            final(s).called == old(s).called,
    {
        s.owed |= s.eligible;
        s.eligible = false;
    }

    fn deliver(&self, scratch: &mut Scratch)
        requires old(scratch).eligible, !old(scratch).called,
        ensures final(scratch).called,
            (steps().next)(Service { left: 1, turn: false },
                Service { left: if final(scratch).called { 0 } else { 1 }, turn: true }),
    /* DRIVER_DELIVER */
}

fn deliver_batch(s: &mut Scratch)
    ensures final(s).called == (old(s).called || old(s).owed),
{
    s.called |= s.owed;
    s.owed = false;
}
}
