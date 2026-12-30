#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
include!("credit.rs");
use std::task::Waker;
// Both adapters invoke Waker::wake. Only its normal-return payload is
// represented here; fair-queue.py pins the actual finish_observer wrapper.
#[path = "../../ritsu-core-proto/proofs/support/requests.rs"]
pub(crate) mod payload;
use payload::Log;
#[verus_spec(
    with Tracked(log): Tracked<&mut Log>
    ensures final(log).calls == old(log).calls.push(w),
)]
fn wake_selected(w: Waker) {
    proof_with! { Tracked(log) }
    payload::requests::call(w);
}
#[path = "../src/sync/grant_request.rs"]
mod grant_request;

verus! {
// Keep even the selections whose tickets have since been collected or
// cancelled. The queue alone no longer contains this information.
pub open spec fn ordered_grants(q: Map<u128,Waker>, live: Set<u128>, next: u128, grants: Seq<u128>) -> bool {
    &&& forall|k:u128| #[trigger] live.contains(k) && !q.contains_key(k) ==> grants.contains(k)
    &&& forall|i:int, j:int| 0 <= i < j < grants.len() ==> grants[i] < grants[j]
    &&& forall|i:int| 0 <= i < grants.len() ==> grants[i] < next
    &&& forall|i:int, k:u128| 0 <= i < grants.len() && #[trigger] q.contains_key(k)
        ==> #[trigger] grants[i] < k
}

proof fn start(cap: usize)
    ensures balanced(Map::<u128,Waker>::empty(), Set::empty(), 0, cap, 0, cap),
        ordered_grants(Map::empty(), Set::empty(), 0, Seq::empty()),
{
    initial(Map::<u128,Waker>::empty(), cap);
}

pub(crate) fn defer(ticket:Option<u128>, free:usize, exhausted:bool) -> (out:bool)
    ensures out == (exhausted && ticket.is_none() && free>0),
{
    exhausted && needs_budget(ticket,free)
}

pub(crate) fn register(q:&mut BTreeMap<u128,Waker>, next:&mut u128, ticket:&mut Option<u128>,
    free:&mut usize, observer:Waker, cap:usize, Ghost(live):Ghost<Set<u128>>,
    Ghost(held):Ghost<nat>, Ghost(grants):Ghost<Seq<u128>>) -> (out:(bool,Option<Waker>))
    requires btree_map_wf(old(q)), balanced(old(q)@,live,*old(next),*old(free),held,cap),
        ordered_grants(old(q)@,live,*old(next),grants),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
        old(ticket).is_some() || *old(free)>0 || *old(next)<u128::MAX,
    ensures btree_map_wf(final(q)),
        ordered_grants(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),grants),
        balanced(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
            *final(free),if out.0 {held+1} else {held},cap),
        out.0 == final(ticket).is_none(),
        out.0 ==> admissible(live,*old(ticket),held,cap),
        out.0 == (if old(ticket).is_none() {*old(free)>0} else {!in_queue(old(q)@,*old(ticket))}),
        out.0 ==> final(q)@==old(q)@ && *final(next)==*old(next)
            && *final(free) + (if old(ticket).is_none() {1int} else {0int}) == *old(free),
        !out.0 ==> *final(free) == 0 && final(q)@ == old(q)@.insert(final(ticket).unwrap(),observer),
{
    attempt(q,next,ticket,free,observer,Ghost(live),Ghost(held),cap)
}

pub open spec fn append(grants:Seq<u128>, wake:Option<(u128,Waker)>) -> Seq<u128> {
    match wake {Some((id,_)) => grants.push(id), None => grants}
}

// One linearization point. None returns a held charge; Some consumes a
// live waiter. The detached output may be dispatched after further steps.
pub(crate) fn relinquish(q:&mut BTreeMap<u128,Waker>, ticket:&mut Option<u128>, free:&mut usize,
    next:u128, cap:usize, Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>,
    Ghost(grants):Ghost<Seq<u128>>) -> (out:(Option<Waker>,Option<(u128,Waker)>))
    requires btree_map_wf(old(q)), balanced(old(q)@,live,next,*old(free),held,cap),
        ordered_grants(old(q)@,live,next,grants),
        match *old(ticket) {Some(id)=>live.contains(id), None=>held>0},
    ensures btree_map_wf(final(q)), final(ticket).is_none(),
        balanced(final(q)@,advance(live,*old(ticket),None),next,*final(free),
            if old(ticket).is_some() {held} else {(held-1) as nat},cap),
        ordered_grants(final(q)@,advance(live,*old(ticket),None),next,append(grants,out.1)),
        out.1.is_some() ==> old(q)@.contains_pair(out.1.unwrap().0,out.1.unwrap().1),
        if in_queue(old(q)@,*old(ticket)) {
            out.1.is_none() && out.0==Some(old(q)@[old(ticket).unwrap()])
            && final(q)@==old(q)@.remove(old(ticket).unwrap()) && *final(free)==*old(free)
        } else {
            out.0.is_none() && given(old(q)@,*old(free),final(q)@,*final(free),out.1,false)
        },
{
    let out=if ticket.is_some() {
        drop_credit(q,ticket,free,next,cap,Ghost(live),Ghost(held))
    } else {
        (None,release_owned(q,free,next,cap,Ghost(live),Ghost(held)))
    };
    proof {
        if let Some((id,_))=out.1 {
            assert(old(q)@.contains_key(id));
            assert(live.contains(id));
            assert forall|k:u128| #[trigger] live.contains(k) && !q@.contains_key(k)
                implies grants.push(id).contains(k) by {
                vstd::seq_lib::lemma_seq_contains_after_push(grants,id,k);
            }
            assert forall|i:int,j:int| 0 <= i < j < grants.push(id).len()
                implies grants.push(id)[i] < grants.push(id)[j] by {
                if j==grants.len() {assert(grants[i]<id);}
            }
        }
    }
    out
}

}

#[verus_spec(
    requires wake.is_some() ==> before@.contains_pair(wake.unwrap().0,wake.unwrap().1),
    ensures final(log)@.calls == match wake {
        None => old(log)@.calls,
        Some((id,_)) => old(log)@.calls.push(before@[id]),
    },
)]
pub(crate) fn dispatch(wake: Option<(u128, Waker)>, before: Ghost<Map<u128, Waker>>, log: &mut Tracked<Log>) {
    proof_with! { Tracked(log.borrow_mut()) }
    grant_request::request_grant(wake);
}
