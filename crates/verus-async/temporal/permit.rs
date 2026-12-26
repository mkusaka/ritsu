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

verus! {
// A channel selection confers a retry, not a reservation. Losing to a
// competing caller can return the target to the tail at any finite rank.
// The second field counts how many such losses are still allowed.
enum Retry {
    Waiting(u128,nat),
    Selected(nat),
    Executing(nat),
    Finished,
}

// After selection an operation can lose the condition either before the
// repoll, or between a positive readiness check and the commit lock.
// Finishing includes observing closure. A cancelled target is excluded.
spec fn retry_step() -> ActionPred<Retry> {
    |s:Retry, t:Retry| match s {
        Retry::Waiting(rank, remaining) =>
            t==Retry::Selected(remaining) // selection or channel closure
            || (rank>0 && t==Retry::Waiting((rank-1) as u128,remaining)),
        Retry::Selected(remaining) =>
            t==Retry::Executing(remaining) || rejoined(t,remaining),
        Retry::Executing(remaining) =>
            t==Retry::Finished || rejoined(t,remaining)
            || (remaining>0 && t==Retry::Executing((remaining-1) as nat)),
        Retry::Finished => t==Retry::Finished,
    }
}

spec fn rejoined(t:Retry, remaining:nat) -> bool {
    match t {
        Retry::Waiting(_,after) => after+1==remaining,
        _ => false,
    }
}

spec fn retry_next() -> ActionPred<Retry> {
    |s:Retry,t:Retry| s==t || retry_step()(s,t)
}

spec fn retry_rank(s:Retry) -> nat {
    let span = u128::MAX as nat + 3;
    match s {
        Retry::Waiting(rank,remaining) => remaining*span + rank as nat + 3,
        Retry::Selected(remaining) => remaining*span + 2,
        Retry::Executing(remaining) => remaining*span + 1,
        Retry::Finished => 0,
    }
}

spec fn within(bound:nat) -> StatePred<Retry> {
    |s:Retry| retry_rank(s)<=bound
}

// Weak fairness requires service or predecessor removal while queued,
// repoll once selected and eventual completion of an executing attempt.
// It does not constrain where the target rejoins after a lost race.
proof fn eventual_retry(model: TempPred<Retry>, bound:nat)
    requires model.entails(always(lift_action(retry_next()))),
        model.entails(weak_fairness(retry_step())),
    ensures model.entails(lift_state(within(bound)).leads_to(lift_state(within(0)))),
        forall|s:Retry| #[trigger] within(0)(s) == (s==Retry::Finished),
{
    assert forall|s:Retry,t:Retry| #[trigger] retry_step()(s,t)
        implies retry_rank(t)<retry_rank(s) || retry_rank(t)==0 by {
        match s {
            Retry::Selected(left) | Retry::Executing(left) => {
                if let Retry::Executing(after) = t {
                    if after < left {
                        let span = u128::MAX as nat + 3;
                        assert(left == after + 1);
                        assert((after + 1)*span == after*span + span) by(nonlinear_arith);
                    }
                }
                if let Retry::Waiting(rank,after) = t {
                    let span = u128::MAX as nat + 3;
                    assert(left == after + 1);
                    assert((after + 1)*span == after*span + span) by(nonlinear_arith);
                    assert(rank as nat + 3 <= span);
                    assert(retry_rank(t) <= left*span);
                }
            }
            _ => {}
        }
    }
    let p = |n:nat| lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        assert forall |s:Retry| #[trigger] within(n)(s) implies enabled(retry_step())(s) by {
            let t=match s {
                Retry::Waiting(r,b) => if r==0 { Retry::Selected(b) }
                    else { Retry::Waiting((r-1) as u128,b) },
                Retry::Selected(b) => Retry::Executing(b),
                _ => Retry::Finished,
            };
            assert(retry_step()(s,t));
        }
        wf1(model,retry_next(),retry_step(),within(n),within((n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
}
}

// Run the temporal predicates against the executable queue client under
// the same verifier invocation. This does not add a Cargo dependency.
mod projection {
use super::{Wait,Retry,handoff,next,retry_next,retry_step};
include!("../../ritsu/proofs/subscription.rs");

verus! {
spec fn in_queue<W>(q:Map<u128,W>, target:u128, remaining:nat) -> Retry {
    Retry::Waiting(ahead(q,target).len() as u128,remaining)
}

proof fn physical_rank<W>(q:&BTreeMap<u128,W>, target:u128)
    ensures ahead(q@,target).len()<=u128::MAX,
{
    assert(key_obeys_cmp_spec::<u128>());
    axiom_spec_btree_map_len(q);
    assert(q@.dom().len()==spec_btree_map_len(q));
    assert(ahead(q@,target).subset_of(q@.dom()));
    vstd::set_lib::lemma_len_subset(ahead(q@,target),q@.dom());
}

// For both grants and retries, an actual oldest-key extraction implements
// one service step. Physical rank fits a ticket because queue keys are
// fresh distinct u128 values and precede the next ticket.
fn service_cut<W>(q:&mut BTreeMap<u128,W>, target:u128, Ghost(remaining):Ghost<nat>)
    -> (out:(u128,W))
    requires btree_map_wf(old(q)), old(q)@.contains_key(target),
    ensures btree_map_wf(final(q)),
        handoff()(Wait::Queued(ahead(old(q)@,target).len()),
            if out.0==target { Wait::Selected } else { Wait::Queued(ahead(final(q)@,target).len()) }),
        retry_step()(in_queue(old(q)@,target,remaining),
            if out.0==target { Retry::Selected(remaining) } else { in_queue(final(q)@,target,remaining) }),
{
    proof { physical_rank(q,target); }
    service(q,target)
}

// Cancelling another queued waiter either stutters or removes a
// predecessor. A selected cancellation can trigger a separate service.
fn cancellation_cut<W>(q:&mut BTreeMap<u128,W>, target:u128, other:u128, Ghost(remaining):Ghost<nat>)
    -> (out:(Option<W>,bool))
    requires btree_map_wf(old(q)), old(q)@.contains_key(target), other!=target,
    ensures btree_map_wf(final(q)), final(q)@.contains_key(target),
        next()(Wait::Queued(ahead(old(q)@,target).len()),Wait::Queued(ahead(final(q)@,target).len())),
        retry_next()(in_queue(old(q)@,target,remaining),in_queue(final(q)@,target,remaining)),
{
    proof { physical_rank(q,target); }
    other_drop(q,target,other)
}

// Sealing a channel detaches every registration, including a target
// with predecessors. The next poll will observe closure or buffered data.
fn close_cut<W>(q:&mut BTreeMap<u128,W>, target:u128, Ghost(left):Ghost<nat>)
    -> (batch:BTreeMap<u128,W>)
    requires btree_map_wf(old(q)), old(q)@.contains_key(target),
    ensures batch@.contains_key(target), !final(q)@.contains_key(target),
        retry_step()(in_queue(old(q)@,target,left),Retry::Selected(left)),
{
    detach(q)
}

// After a rejected commit the next subscription has no ticket. Other
// operations may already have restored readiness by this lock cut.
fn rejoin_cut<W>(q:&mut BTreeMap<u128,W>, counter:&mut u128, ticket:&mut Option<u128>,
    value:W, ready:bool, Ghost(left):Ghost<nat>) -> (out:(bool,Option<W>))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(counter)), *old(counter)<u128::MAX,
        old(ticket).is_none(), left>0,
    ensures btree_map_wf(final(q)), out.0==ready,
        out.0 == final(ticket).is_none(),
        retry_step()(Retry::Executing(left),
            if out.0 { Retry::Executing((left-1) as nat) }
            else { in_queue(final(q)@,final(ticket).unwrap(),(left-1) as nat) }),
{
    let out=poll_retry(q,counter,ticket,value,ready);
    if !out.0 {
        proof { physical_rank(q,ticket.unwrap()); }
    }
    out
}

// The selected waiter either consumes readiness or spends one loss and
// rejoins at the back. A spurious poll cannot change its rank.
fn poll_cut<W>(q:&mut BTreeMap<u128,W>, counter:&mut u128, ticket:&mut Option<u128>,
    value:W, ready:bool, Ghost(left):Ghost<nat>) -> (out:(bool,Option<W>))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(counter)), *old(counter)<u128::MAX,
        old(ticket).is_some(), old(ticket).unwrap()<*old(counter),
        old(q)@.contains_key(old(ticket).unwrap()) || ready || left>0,
    ensures btree_map_wf(final(q)),
        retry_next()(
            if old(q)@.contains_key(old(ticket).unwrap()) {
                in_queue(old(q)@,old(ticket).unwrap(),left)
            } else { Retry::Selected(left) },
            if out.0 { Retry::Executing(left) } else {
                in_queue(final(q)@,final(ticket).unwrap(),
                    if *old(ticket)==*final(ticket) { left } else { (left-1) as nat })
            }),
{
    let id = ticket.unwrap();
    let out = poll_retry(q,counter,ticket,value,ready);
    proof { physical_rank(q,id); }
    if !out.0 {
        if ticket.unwrap()==id {
            assert(ahead(old(q)@,id) =~= ahead(q@,id));
        } else {
            assert(left>0 && ticket.unwrap()==*old(counter));
        }
    }
    out
}
}
}

mod payload {
use super::{Retry,retry_step};
include!("../../ritsu/proofs/channel.rs");

verus! {
// None means that readiness was true again at the subsequent check.
// That retry still spends one loss even without joining the queue.
spec fn after_attempt(blocked:bool, remaining:nat, requeue:Option<u128>) -> Retry {
    if !blocked { Retry::Finished }
    else { match requeue {
        Some(rank) => Retry::Waiting(rank,(remaining-1) as nat),
        None => Retry::Executing((remaining-1) as nat),
    } }
}

fn writer<T>(q:&mut VecDeque<T>, closed:bool, limit:usize, value:T,
    Ghost(left):Ghost<nat>,Ghost(requeue):Ghost<Option<u128>>)
    -> (out:Result<(),TrySendError<T>>)
    requires old(q)@.len()<=limit, !closed && old(q)@.len()==limit ==> left>0,
    ensures retry_step()(Retry::Executing(left),
        after_attempt(out==Err::<(),_>(TrySendError::Full(value)),left,requeue)),
        out.is_ok() ==> final(q)@==old(q)@.push(value),
        out.is_err() ==> final(q)@==old(q)@,
{
    commit(q,closed,limit,value)
}

fn reader<T>(q:&mut VecDeque<T>, closed:bool, Ghost(left):Ghost<nat>,
    Ghost(requeue):Ghost<Option<u128>>) -> (out:Result<T,TryRecvError>)
    requires !closed && old(q)@.len()==0 ==> left>0,
    ensures retry_step()(Retry::Executing(left),
        after_attempt(out==Err::<T,_>(TryRecvError::Empty),left,requeue)),
        out.is_ok() ==> out.unwrap()==old(q)@[0],
        out.is_err() ==> final(q)@==old(q)@,
{
    consume(q,closed)
}
}
}
