//! Conditional service of a particular queued lock or permit waiter.
//! The projection hides arrivals behind it. Removing a predecessor while
//! waiting decreases its rank. Selection reserves a grant until observation.
include!("service.rs");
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
use super::{Wait,Retry,handoff,retry_step};
include!("../../ritsu/proofs/exclusive_endpoint.rs");
include!("sleepers.rs");
include!("signal_rights.rs");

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

// Cancellation consumes a physical ticket and either withdraws the
// pending observer or redirects a selected retry to the oldest peer.
fn cancellation_cut<W,P,const SEND:bool>(q:&mut BTreeMap<u128,W>,state:&mut Suspended<P,SEND>,target:u128,
    next:u128,used:usize,limit:usize,closed:bool,Ghost(m):Ghost<Owners>,Ghost(f):Ghost<nat>,
    Ghost(remaining):Ghost<nat>)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),covers(old(q)@,m.dom(),next,used as int,limit,closed,SEND),
        old(q)@.contains_key(target),old(state).role.ticket.is_some(),old(state).role.ticket!=Some(target),
        assigned(m,f,old(state).role.ticket),
    ensures btree_map_wf(final(q)),final(state).role.ticket.is_none(),
        final(state).payload==old(state).payload,
        advances(m,f,old(state).role.ticket,None),
        covers(final(q)@,update(m,f,old(state).role.ticket,None).dom(),next,used as int,limit,closed,SEND),
        super::retry_next()(in_queue(old(q)@,target,remaining),
            if final(q)@.contains_key(target) {in_queue(final(q)@,target,remaining)}
            else {Retry::Selected(remaining)}),
        !final(q)@.contains_key(target) ==> out.1==Some((target,old(q)@[target])),
{
    proof {physical_rank(q,target);}
    let other=state.role.ticket.unwrap();
    assert(m.contains_key(other));
    assert(!m.contains_key(next));
    let out=cancel(q,&mut state.role.ticket,next,used,limit,closed,SEND,Ghost(m.dom()));
    proof {
        advance(m,f,old(state).role.ticket,None,next);
        let key=if out.1.is_some() {out.1.unwrap().0} else {other};
        if key!=target {rank_after_removal(old(q)@,key,target);}
    }
    out
}

// Sealing a channel detaches every registration, including a target
// with predecessors. The next poll will observe closure or buffered data.
fn close_cut<T,W>(fifo:&mut VecDeque<T>,closed:&mut bool,discard:bool,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,rn:u128,wn:u128,limit:usize,
    Ghost(rl):Ghost<Set<u128>>,Ghost(wl):Ghost<Set<u128>>,target:u128,Ghost(left):Ghost<nat>)
    -> (out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<VecDeque<T>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        covers(old(readers)@,rl,rn,old(fifo)@.len() as int,limit,*old(closed),false),
        covers(old(writers)@,wl,wn,old(fifo)@.len() as int,limit,*old(closed),true),
    ensures *final(closed),out.0.is_some()==!*old(closed),
        covers(final(readers)@,rl,rn,final(fifo)@.len() as int,limit,true,false),
        covers(final(writers)@,wl,wn,final(fifo)@.len() as int,limit,true,true),
        old(readers)@.contains_key(target) ==> out.0.is_some() && out.0.unwrap().0@.contains_key(target)
            && retry_step()(in_queue(old(readers)@,target,left),Retry::Selected(left)),
        old(writers)@.contains_key(target) ==> out.0.is_some() && out.0.unwrap().1@.contains_key(target)
            && retry_step()(in_queue(old(writers)@,target,left),Retry::Selected(left)),
        if discard {out.1.is_some() && out.1.unwrap()@==old(fifo)@ && final(fifo)@.len()==0}
            else {out.1.is_none() && final(fifo)@==old(fifo)@},
{
    seal_and_detach(fifo,closed,discard,readers,writers,rn,wn,limit,Ghost(rl),Ghost(wl))
}

// A spurious poll refreshes only its observer. The guarded mutation
// must not run even when an unrelated retry currently has capacity.
fn spurious<W,P,const SEND:bool>(q:&mut BTreeMap<u128,W>,next:&mut u128,state:&mut Suspended<P,SEND>,
    observer:W,ready:bool,Ghost(left):Ghost<nat>) -> (out:(Option<P>,Option<W>))
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),
        queued(old(q)@,old(state).role.ticket),old(state).payload.is_some(),
    ensures out.0.is_none(),*final(state)==*old(state),
        in_queue(old(q)@,old(state).role.ticket.unwrap(),left)
            ==in_queue(final(q)@,final(state).role.ticket.unwrap(),left),
{
    let id=state.role.ticket.unwrap();
    let result=retry_cut!(poll_retry(q,next,&mut state.role.ticket,observer,ready),consume_pending(state));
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
    next:&mut u128,state:&mut Suspended<T,true>,wake:W,Ghost(left):Ghost<nat>,
    readers:&mut BTreeMap<u128,W>,rn:u128,Ghost(rl):Ghost<Owners>,Ghost(wl):Ghost<Owners>,Ghost(f):Ghost<nat>)
    -> (out:(Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires old(state).payload.is_some(),btree_map_wf(old(q)),btree_map_wf(old(readers)),
        covers(old(readers)@,rl.dom(),rn,old(fifo)@.len() as int,limit,closed,false),
        covers(old(q)@,wl.dom(),*old(next),old(fifo)@.len() as int,limit,closed,true),
        may_poll(old(q)@,old(state).role.ticket,*old(next),closed,old(fifo)@.len(),limit,true),old(state).role.ticket.is_some(),assigned(wl,f,old(state).role.ticket),
        !queued(old(q)@,old(state).role.ticket),
        !closed && old(fifo)@.len()==limit ==> left>0,
    ensures retry_step()(Retry::Selected(left),outcome(final(q)@,final(state).role.ticket,left)),
        advances(wl,f,old(state).role.ticket,final(state).role.ticket),
        covers(final(readers)@,rl.dom(),rn,final(fifo)@.len() as int,limit,closed,false),
        covers(final(q)@,update(wl,f,old(state).role.ticket,final(state).role.ticket).dom(),*final(next),
            final(fifo)@.len() as int,limit,closed,true),
        out.0.is_some()==final(state).role.ticket.is_none(),out.0.is_some()==final(state).payload.is_none(),
        out.0.is_none() ==> final(state).payload==old(state).payload && final(fifo)@==old(fifo)@,
        out.0==Some(Ok::<(),T>(())) ==> final(fifo)@==old(fifo)@.push(old(state).payload.unwrap()),
        closed ==> out.0==Some(Err::<(),T>(old(state).payload.unwrap())),
{
    assert(wl.contains_key(state.role.ticket.unwrap()));
    assert(!wl.contains_key(*next));
    let result=send(fifo,closed,limit,&mut state.payload,readers,q,rn,next,&mut state.role.ticket,
        wake,true,Ghost(rl.dom()),Ghost(wl.dom()));
    proof {advance(wl,f,old(state).role.ticket,state.role.ticket,*old(next));}
    if result.0.is_none() {
        proof { physical_rank(q,state.role.ticket.unwrap()); }
    }
    result
}

fn retry_reader<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,q:&mut BTreeMap<u128,W>,
    next:&mut u128,state:&mut Suspended<(),false>,wake:W,Ghost(left):Ghost<nat>,
    writers:&mut BTreeMap<u128,W>,wn:u128,Ghost(rl):Ghost<Owners>,Ghost(wl):Ghost<Owners>,Ghost(f):Ghost<nat>)
    -> (out:(Option<Option<T>>,Option<W>,Option<(u128,W)>))
    requires old(state).payload.is_some(),btree_map_wf(old(q)),btree_map_wf(old(writers)),
        covers(old(writers)@,wl.dom(),wn,old(fifo)@.len() as int,limit,closed,true),
        covers(old(q)@,rl.dom(),*old(next),old(fifo)@.len() as int,limit,closed,false),
        may_poll(old(q)@,old(state).role.ticket,*old(next),closed,old(fifo)@.len(),limit,false),old(state).role.ticket.is_some(),assigned(rl,f,old(state).role.ticket),
        !queued(old(q)@,old(state).role.ticket),
        !closed && old(fifo)@.len()==0 ==> left>0,
    ensures retry_step()(Retry::Selected(left),outcome(final(q)@,final(state).role.ticket,left)),
        advances(rl,f,old(state).role.ticket,final(state).role.ticket),
        covers(final(writers)@,wl.dom(),wn,final(fifo)@.len() as int,limit,closed,true),
        covers(final(q)@,update(rl,f,old(state).role.ticket,final(state).role.ticket).dom(),*final(next),
            final(fifo)@.len() as int,limit,closed,false),
        out.0.is_some()==final(state).role.ticket.is_none(),out.0.is_some()==final(state).payload.is_none(),
        out.0.is_none() ==> final(fifo)@==old(fifo)@,
        old(fifo)@.len()>0 ==> out.0==Some(Some(old(fifo)@[0])),
        closed && old(fifo)@.len()==0 ==> out.0==Some(None::<T>),
{
    assert(rl.contains_key(state.role.ticket.unwrap()));
    assert(!rl.contains_key(*next));
    let result=receive(fifo,closed,limit,q,writers,next,wn,&mut state.role.ticket,wake,Ghost(rl.dom()),Ghost(wl.dom()));
    proof {advance(rl,f,old(state).role.ticket,state.role.ticket,*old(next));}
    if result.0.is_none() {
        proof { physical_rank(q,state.role.ticket.unwrap()); }
    } else {
        consume_pending(state);
    }
    result
}
}
include!("fifo_payload.rs");
include!("exclusive_progress.rs");
include!("closed_fifo.rs");
include!("close_dispatch.rs");
}
mod mutex_projection { include!("lock_service.rs"); }
mod credit_projection { include!("credit_service.rs"); }
mod role_progress { include!("role_progress.rs"); }
