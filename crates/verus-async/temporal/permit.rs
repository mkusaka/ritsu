//! Conditional service of a particular queued lock or permit waiter.
//! The projection hides arrivals behind it. Removing a predecessor while
//! waiting decreases its rank. Selection reserves a grant until observation.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;

verus! {
enum Wait {
    Queued(nat),
    Selected,
    Observed,
}

spec fn handoff() -> ActionPred<Wait> {
    |s: Wait, t: Wait| match s {
        Wait::Queued(rank) => if rank == 0 { t == Wait::Selected }
            else { t == Wait::Queued((rank - 1) as nat) },
        _ => false,
    }
}

spec fn observe() -> ActionPred<Wait> {
    |s: Wait, t: Wait| s == Wait::Selected && t == Wait::Observed
}

spec fn next() -> ActionPred<Wait> {
    |s: Wait, t: Wait| {
        ||| s == t
        ||| handoff()(s,t)
        ||| observe()(s,t)
    }
}

spec fn queued(rank:nat) -> StatePred<Wait> {
    |s: Wait| s == Wait::Queued(rank)
}
spec fn selected() -> StatePred<Wait> { |s: Wait| s == Wait::Selected }
spec fn consumed() -> StatePred<Wait> { |s: Wait| s == Wait::Observed }

// The tracked waiter does not cancel. Weak fairness here means a queued
// waiter eventually sees a release/forward or predecessor withdrawal.
// No assumption says _this_ waiter must be selected.
proof fn eventual_selection(model: TempPred<Wait>, rank:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
    ensures model.entails(lift_state(queued(rank)).leads_to(lift_state(selected()))),
    decreases rank,
{
    let p = queued(rank);
    assert forall|s:Wait| #[trigger] p(s) implies enabled(handoff())(s) by {
        let t = if rank == 0 { Wait::Selected } else { Wait::Queued((rank-1) as nat) };
        assert(handoff()(s,t));
    }
    if rank == 0 {
        wf1(model, next(), handoff(), p, selected());
    } else {
        let smaller = (rank - 1) as nat;
        wf1(model, next(), handoff(), p, queued(smaller));
        eventual_selection(model,smaller);
        leads_to_trans(model,lift_state(p),lift_state(queued(smaller)),lift_state(selected()));
    }
}

proof fn eventual_observation(model: TempPred<Wait>, rank:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(queued(rank)).leads_to(lift_state(consumed()))),
{
    let p = selected();
    assert forall|s:Wait| #[trigger] p(s) implies enabled(observe())(s) by {
        assert(observe()(s, Wait::Observed));
    }
    wf1(model,next(),observe(),p,consumed());
    eventual_selection(model,rank);
    leads_to_trans(model,lift_state(queued(rank)),lift_state(p),lift_state(consumed()));
}
}
fn main() {}
