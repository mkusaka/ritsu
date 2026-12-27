// Ghost tickets never wrap. Track one wake that requires a new enqueue.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
use std::collections::VecDeque;
include!("../src/machine.rs");
define_machine!(verus, [open spec]);
#[path = "../../ritsu/src/turn.rs"]
mod turn;
use turn::{choose, Turn};
#[path = "../../ritsu/src/dispatch_steps.rs"]
mod dispatch_steps;
use dispatch_steps::{enqueue_task, next_turn};

verus! {
enum Phase { Pending, Delivered, Published(nat) }

struct Fifo {
    head: nat,
    tail: nat,
    phase: Phase,
}

spec fn deliver() -> ActionPred<Fifo> {
    |s: Fifo, t: Fifo| s.phase == Phase::Pending
        && t == (Fifo { phase: Phase::Delivered, ..s })
}

// Pick the real tail at publication time. Other arrivals may overtake this
// wake before publication but cannot increase its rank afterwards.
spec fn publish() -> ActionPred<Fifo> {
    |s: Fifo, t: Fifo| s.phase == Phase::Delivered
        && t == (Fifo { phase: Phase::Published(s.tail), tail: s.tail + 1, ..s })
}

spec fn service() -> ActionPred<Fifo> {
    |s: Fifo, t: Fifo| s.head < s.tail && t == (Fifo { head: s.head + 1, ..s })
}

spec fn next() -> ActionPred<Fifo> {
    |s: Fifo, t: Fifo| {
        ||| t == s
        ||| deliver()(s, t)
        ||| publish()(s, t)
        ||| service()(s, t)
        ||| t == (Fifo { tail: s.tail + 1, ..s })
    }
}

spec fn pending() -> StatePred<Fifo> {
    |s: Fifo| s.head <= s.tail && s.phase == Phase::Pending
}

spec fn delivered() -> StatePred<Fifo> {
    |s: Fifo| s.head <= s.tail && s.phase == Phase::Delivered
}

spec fn queued() -> StatePred<Fifo> {
    |s: Fifo| match s.phase {
        Phase::Published(ticket) => s.head <= ticket < s.tail,
        _ => false,
    }
}

spec fn waiting(ahead: nat) -> StatePred<Fifo> {
    |s: Fifo| s.phase == Phase::Published(s.head + ahead) && s.head + ahead < s.tail
}

spec fn served() -> StatePred<Fifo> {
    |s: Fifo| match s.phase {
        Phase::Published(ticket) => ticket < s.head,
        _ => false,
    }
}

// No fairness assumption on service of an individual ticket.
proof fn fifo_progress(model: TempPred<Fifo>, ahead: nat)
    requires
        model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures
        model.entails(lift_state(waiting(ahead)).leads_to(lift_state(served()))),
    decreases ahead,
{
    let p = waiting(ahead);
    assert forall |s: Fifo| #[trigger] p(s) implies enabled(service())(s) by {
        let t = Fifo { head: s.head + 1, ..s };
        assert(service()(s, t));
    }
    if ahead == 0 {
        wf1(model, next(), service(), p, served());
    } else {
        let smaller = (ahead - 1) as nat;
        let q = waiting(smaller);
        wf1(model, next(), service(), p, q);
        fifo_progress(model, smaller);
        leads_to_trans(model, lift_state(p), lift_state(q), lift_state(served()));
    }
}

proof fn queued_progress(model: TempPred<Fifo>)
    requires
        model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(queued()).leads_to(lift_state(served()))),
{
    let by_rank = |ahead: nat| lift_state(waiting(ahead));
    let goal = lift_state(served());
    assert forall |a: nat| #[trigger] model.entails(by_rank(a).leads_to(goal)) by {
        fifo_progress(model, a);
    }
    leads_to_exists_intro(model, by_rank, goal);
    assert forall |ex: Execution<Fifo>| #[trigger] lift_state(queued()).satisfied_by(ex)
        implies tla_exists(by_rank).satisfied_by(ex) by {
        let s = ex.head();
        match s.phase {
            Phase::Published(ticket) => {
                let rank = (ticket - s.head) as nat;
                assert(by_rank(rank).satisfied_by(ex));
            }
            _ => {},
        }
    }
    entails_implies_leads_to(model, lift_state(queued()), tla_exists(by_rank));
    leads_to_trans(model, lift_state(queued()), tla_exists(by_rank), goal);
}

proof fn wake_progress(model: TempPred<Fifo>)
    requires
        model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(deliver())),
        model.entails(weak_fairness(publish())),
        model.entails(weak_fairness(service())),
    ensures
        model.entails(lift_state(pending()).leads_to(lift_state(delivered()))),
        model.entails(lift_state(delivered()).leads_to(lift_state(queued()))),
        model.entails(lift_state(pending()).leads_to(lift_state(served()))),
{
    assert forall |s: Fifo| #[trigger] pending()(s) implies enabled(deliver())(s) by {
        let t = Fifo { phase: Phase::Delivered, ..s };
        assert(deliver()(s, t));
    }
    assert forall |s: Fifo| #[trigger] delivered()(s) implies enabled(publish())(s) by {
        let t = Fifo { phase: Phase::Published(s.tail), tail: s.tail + 1, ..s };
        assert(publish()(s, t));
    }
    wf1(model, next(), deliver(), pending(), delivered());
    wf1(model, next(), publish(), delivered(), queued());
    queued_progress(model);
    leads_to_trans(model, lift_state(pending()), lift_state(delivered()), lift_state(queued()));
    leads_to_trans(model, lift_state(pending()), lift_state(queued()), lift_state(served()));
}
}

verus! {
// The ready queue of a local executor holds the tickets from head to tail.
// The tracked wake is the entry at its own ticket.
spec fn represents(queue: Seq<u64>, s: Fifo, id: u64) -> bool {
    &&& s.tail == s.head + queue.len()
    &&& match s.phase {
        Phase::Published(ticket) => {
            &&& ticket < s.tail
            &&& s.head <= ticket ==> queue[ticket - s.head] == id
        },
        _ => true,
    }
}

fn publish_wake(queue: &mut VecDeque<u64>, id: u64, Ghost(s): Ghost<Fifo>) -> (t: Ghost<Fifo>)
    requires represents(old(queue)@, s, id), s.phase == Phase::Delivered,
    ensures publish()(s, t@), represents(final(queue)@, t@, id), queued()(t@),
{
    enqueue_task(queue, id);
    Ghost(Fifo { phase: Phase::Published(s.tail), tail: s.tail + 1, ..s })
}

// Another arrival keeps the position of the tracked wake.
fn arrive_after(queue: &mut VecDeque<u64>, other: u64, id: u64, Ghost(s): Ghost<Fifo>) -> (t: Ghost<Fifo>)
    requires represents(old(queue)@, s, id),
    ensures next()(s, t@), represents(final(queue)@, t@, id), t@.phase == s.phase, t@.head == s.head,
{
    enqueue_task(queue, other);
    Ghost(Fifo { tail: s.tail + 1, ..s })
}

// A turn without a ready root serves the queue. The turn that passes the
// tracked ticket returns the tracked task.
fn serve_turn(queue: &mut VecDeque<u64>, id: u64, Ghost(s): Ghost<Fifo>) -> (out: (Option<u64>, Ghost<Fifo>))
    requires represents(old(queue)@, s, id), old(queue)@.len() > 0,
    ensures
        service()(s, out.1@),
        represents(final(queue)@, out.1@, id),
        queued()(s) && served()(out.1@) ==> out.0 == Some(id),
        queued()(s) && !served()(out.1@) ==> queued()(out.1@),
{
    let (_, task) = next_turn(false, queue);
    (task, Ghost(Fifo { head: s.head + 1, ..s }))
}
}

fn main() {}
