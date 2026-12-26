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
    Finished,
}

// The selected operation can lose its condition before repoll.
// Recheck and payload mutation share a single locked transition.
// Finishing includes observing closure. A cancelled target is excluded.
spec fn retry_step() -> ActionPred<Retry> {
    |s:Retry, t:Retry| match s {
        Retry::Waiting(rank, remaining) =>
            t==Retry::Selected(remaining) // selection or channel closure
            || (rank>0 && t==Retry::Waiting((rank-1) as u128,remaining)),
        Retry::Selected(remaining) =>
            t==Retry::Finished || rejoined(t,remaining),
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
    let span = u128::MAX as nat + 2;
    match s {
        Retry::Waiting(rank,remaining) => remaining*span + rank as nat + 2,
        Retry::Selected(remaining) => remaining*span + 1,
        Retry::Finished => 0,
    }
}

spec fn within(bound:nat) -> StatePred<Retry> {
    |s:Retry| retry_rank(s)<=bound
}

// Weak fairness requires service or predecessor removal while queued,
// and eventual repoll after selection.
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
            Retry::Selected(left) => {
                if let Retry::Waiting(rank,after) = t {
                    let span = u128::MAX as nat + 2;
                    assert(left == after + 1);
                    assert((after + 1)*span == after*span + span) by(nonlinear_arith);
                    assert(rank as nat + 2 <= span);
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
use super::{Wait,Retry,handoff,next,retry_step};
include!("../../ritsu/proofs/composed.rs");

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
        super::retry_next()(in_queue(old(q)@,target,remaining),in_queue(final(q)@,target,remaining)),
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

// A spurious poll refreshes only its observer. The guarded mutation
// must not run even when an unrelated retry currently has capacity.
fn spurious<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    value:W,ready:bool,Ghost(left):Ghost<nat>) -> (out:(Option<bool>,Option<W>))
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),*old(next)<u128::MAX,
        queued(old(q)@,*old(ticket)),
    ensures out.0.is_none(),*final(ticket)==*old(ticket),
        in_queue(old(q)@,old(ticket).unwrap(),left)==in_queue(final(q)@,final(ticket).unwrap(),left),
{
    let id=ticket.unwrap();
    let result=retry_cut!(poll_retry(q,next,ticket,value,ready),true);
    assert(ahead(old(q)@,id) =~= ahead(q@,id));
    result
}

// Completed cuts include the payload mutation. A lost race requeues
// under a fresh key and spends one unit of the finite interference bound.
spec fn outcome<W>(q:Map<u128,W>, ticket:Option<u128>,left:nat) -> Retry {
    match ticket {
        None=>Retry::Finished,
        Some(id)=>in_queue(q,id,(left-1) as nat),
    }
}

fn retry_sender<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,value:&mut Option<T>,Ghost(left):Ghost<nat>)
    -> (out:(Option<Result<(),T>>,Option<W>))
    requires old(fifo)@.len()<=limit,old(value).is_some(),btree_map_wf(old(q)),
        fresh(old(q)@,*old(next)),*old(next)<u128::MAX,closed ==> old(q)@.is_empty(),
        old(ticket).is_some(), !queued(old(q)@,*old(ticket)),
        !closed && old(fifo)@.len()==limit ==> left>0,
    ensures retry_step()(Retry::Selected(left),outcome(final(q)@,*final(ticket),left)),
        out.0.is_some()==final(ticket).is_none(),
        out.0.is_none() ==> *final(value)==*old(value) && final(fifo)@==old(fifo)@,
        out.0==Some(Ok::<(),T>(())) ==> final(fifo)@==old(fifo)@.push(old(value).unwrap()),
        closed ==> out.0==Some(Err::<(),T>(old(value).unwrap())),
{
    let result=send_cut(fifo,closed,limit,q,next,ticket,wake,value);
    if !result.0.is_some() {
        proof { physical_rank(q,ticket.unwrap()); }
    }
    result
}

fn retry_reader<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,Ghost(left):Ghost<nat>)
    -> (out:(Option<Option<T>>,Option<W>))
    requires old(fifo)@.len()<=limit,btree_map_wf(old(q)),
        fresh(old(q)@,*old(next)),*old(next)<u128::MAX,closed ==> old(q)@.is_empty(),
        old(ticket).is_some(), !queued(old(q)@,*old(ticket)),
        !closed && old(fifo)@.len()==0 ==> left>0,
    ensures retry_step()(Retry::Selected(left),outcome(final(q)@,*final(ticket),left)),
        out.0.is_some()==final(ticket).is_none(),
        out.0.is_none() ==> final(fifo)@==old(fifo)@,
        old(fifo)@.len()>0 ==> out.0==Some(Some(old(fifo)@[0])),
        closed && old(fifo)@.len()==0 ==> out.0==Some(None::<T>),
{
    let result=receive_cut(fifo,closed,limit,q,next,ticket,wake);
    if result.0.is_none() {
        proof { physical_rank(q,ticket.unwrap()); }
    }
    result
}
}
}
