// The head and tail are ghost ticket numbers, never wrapping machine counters.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;

verus! {
struct Fifo {
    head: nat,
    tail: nat,
}

spec fn service() -> ActionPred<Fifo> {
    |s: Fifo, t: Fifo| s.head < s.tail && t == (Fifo { head: s.head + 1, ..s })
}

spec fn next() -> ActionPred<Fifo> {
    |s: Fifo, t: Fifo| {
        ||| t == s
        ||| service()(s, t)
        ||| t == (Fifo { tail: s.tail + 1, ..s })
    }
}

spec fn waiting(ticket: nat, ahead: nat) -> StatePred<Fifo> {
    |s: Fifo| s.head + ahead == ticket && ticket < s.tail
}

spec fn served(ticket: nat) -> StatePred<Fifo> {
    |s: Fifo| ticket < s.head
}

// No per-ticket fairness assumption. Arrivals cannot increase the rank.
proof fn fifo_progress(model: TempPred<Fifo>, ticket: nat, ahead: nat)
    requires
        model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures
        model.entails(lift_state(waiting(ticket, ahead)).leads_to(lift_state(served(ticket)))),
    decreases ahead,
{
    let p = waiting(ticket, ahead);
    assert forall |s: Fifo| #[trigger] p(s) implies enabled(service())(s) by {
        let t = Fifo { head: s.head + 1, ..s };
        assert(service()(s, t));
    }
    if ahead == 0 {
        wf1(model, next(), service(), p, served(ticket));
    } else {
        let smaller = (ahead - 1) as nat;
        let q = waiting(ticket, smaller);
        wf1(model, next(), service(), p, q);
        fifo_progress(model, ticket, smaller);
        leads_to_trans(model, lift_state(p), lift_state(q), lift_state(served(ticket)));
    }
}
}

fn main() {}
