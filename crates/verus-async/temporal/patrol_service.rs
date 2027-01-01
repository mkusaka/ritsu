//! Conditional service of a stable busy interval. The native projection
//! `link_patrol` gives the rank: one plus the number of unprimed rows while
//! the owner has not been attempted, and zero at the first attempt.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
fn main() {}

verus! {

spec fn iteration() -> ActionPred<nat> { |s: nat, t: nat| t <= s }

// Fairness is of the responsible helper's due looks, not of a successful
// attempt or selection of any particular helper.
spec fn due() -> ActionPred<nat> { |s: nat, t: nat| t < s || s == 0 && t == 0 }

spec fn bound(k: nat) -> StatePred<nat> { |r: nat| r <= k }

proof fn busy_suffix(model: TempPred<nat>, k: nat)
    requires model.entails(always(lift_action(iteration()))), model.entails(weak_fairness(due())),
    ensures model.entails(lift_state(bound(k)).leads_to(lift_state(bound(0)))),
    decreases k,
{
    let lower = if k == 0 { 0nat } else { (k - 1) as nat };
    let p = bound(k);
    assert forall|r: nat| #[trigger] p(r) implies enabled(due())(r) by {
        assert(due()(r, 0));
    }
    wf1(model, iteration(), due(), p, bound(lower));
    if k > 0 {
        busy_suffix(model, lower);
        leads_to_trans(model, lift_state(p), lift_state(bound(lower)), lift_state(bound(0)));
    }
}

}
