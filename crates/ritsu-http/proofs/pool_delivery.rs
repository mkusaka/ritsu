#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../ritsu/proofs/semaphore_history.rs"]
mod grants;
#[path = "../src/capacity_steps.rs"]
mod capacity;
#[path = "../src/idle_steps.rs"]
mod idle;
use capacity::{count, Counter};
use grants::{advance, append, balanced, in_queue, ordered_grants, payload::Log};
use std::{collections::{BTreeMap, VecDeque}, task::Waker};
use vstd::{prelude::*, std_specs::btree::*};
fn main() {}

verus! {
// One admission line (origin or total). A live ticket outside the map
// already owns a grant, including while its callback is in flight.
spec fn delivered(before:Map<u128,Waker>, free:usize, after:Map<u128,Waker>, available:usize,
    live:Set<u128>, wake:Option<(u128,Waker)>, calls:Seq<Waker>, done:Seq<Waker>) -> bool {
    &&& available > 0 ==> after.is_empty()
    &&& match wake {
        None => before.is_empty() && after.is_empty() && available == free+1 && done == calls,
        Some((id,w)) => live.contains(id) && !after.contains_key(id) && before.contains_pair(id,w)
            && after == before.remove(id) && available == 0 && done == calls.push(w)
            && forall|k:u128| #[trigger] before.contains_key(k) ==> id <= k,
    }
}

// None returns an owned permit; Some cancels a selected acquisition.
fn handoff(q:&mut BTreeMap<u128,Waker>, ticket:&mut Option<u128>, free:&mut usize,
    next:u128, cap:usize, Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>,
    Ghost(history):Ghost<Seq<u128>>, log:&mut Tracked<Log>) -> (wake:Ghost<Option<(u128,Waker)>>)
    requires btree_map_wf(old(q)), balanced(old(q)@,live,next,*old(free),held,cap),
        ordered_grants(old(q)@,live,next,history), !in_queue(old(q)@,*old(ticket)),
        match *old(ticket) {Some(id)=>live.contains(id), None=>held>0},
    ensures btree_map_wf(final(q)), final(ticket).is_none(),
        balanced(final(q)@,advance(live,*old(ticket),None),next,*final(free),
            if old(ticket).is_some() {held} else {(held-1) as nat},cap),
        ordered_grants(final(q)@,advance(live,*old(ticket),None),next,append(history,wake@)),
        delivered(old(q)@,*old(free),final(q)@,*final(free),advance(live,*old(ticket),None),
            wake@,old(log)@.calls,final(log)@.calls),
{
    let (_, wake) = grants::relinquish(q,ticket,free,next,cap,Ghost(live),Ghost(held),Ghost(history));
    let ghost selected = wake;
    grants::dispatch(wake, Ghost(old(q)@), log);
    Ghost(selected)
}

// A stale callback may run last. Cancel the selected ticket before
// dispatch and check both requests, not just the last wake observed.
fn cancel_in_flight(q:&mut BTreeMap<u128,Waker>, free:&mut usize, next:u128, cap:usize,
    Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>, Ghost(history):Ghost<Seq<u128>>,
    log:&mut Tracked<Log>) -> (out:Ghost<(u128,Option<(u128,Waker)>)>)
    requires btree_map_wf(old(q)), balanced(old(q)@,live,next,*old(free),held,cap),
        ordered_grants(old(q)@,live,next,history), held>0, !old(q)@.is_empty(),
    ensures old(q)@.contains_key(out@.0),
        balanced(final(q)@,live.remove(out@.0),next,*final(free),(held-1) as nat,cap),
        ordered_grants(final(q)@,live.remove(out@.0),next,append(history.push(out@.0),out@.1)),
        delivered(old(q)@.remove(out@.0),0,final(q)@,*final(free),live.remove(out@.0),out@.1,
            old(log)@.calls,final(log)@.calls.drop_last()),
        final(log)@.calls.len()>0, final(log)@.calls.last()==old(q)@[out@.0],
{
    let mut owned = None;
    let (_,first) = grants::relinquish(q,&mut owned,free,next,cap,Ghost(live),Ghost(held),Ghost(history));
    let (id,waker) = first.unwrap();
    let mut ticket = Some(id);
    let second = handoff(q,&mut ticket,free,next,cap,Ghost(live),Ghost((held-1) as nat),
        Ghost(history.push(id)),log);
    let ghost calls = log@.calls;
    grants::dispatch(Some((id,waker)),Ghost(old(q)@),log);
    assert(log@.calls.drop_last() =~= calls);
    Ghost((id,second@))
}

// The map and every live origin acquisition retain their account.
// Held permits include callers suspended at the total await.
fn retain_origin(owners:usize, Ghost(q):Ghost<Map<u128,Waker>>, Ghost(live):Ghost<Set<u128>>,
    next:u128, free:usize, Ghost(held):Ghost<nat>, cap:usize) -> (keep:bool)
    requires balanced(q,live,next,free,held,cap), owners >= 1 + live.len() + held,
    ensures !keep ==> q.is_empty() && live.is_empty() && held==0 && free==cap,
{
    let keep = capacity::keep_account(owners);
    proof {
        if !keep {
            assert(live.is_empty());
            assert(q.dom().is_empty());
        }
    }
    keep
}

// Project either counter and its admission line. The queue is the
// returning origin's deque, before optional global eviction. A failed
// connector or an uncached stream retires its place instead.
fn finish<C:Counter,T>(counter:&mut C, queue:&mut VecDeque<T>, removed:&mut Vec<T>,
    slot:&mut Option<T>, clean:bool, local:usize, total:usize, q:&mut BTreeMap<u128,Waker>,
    free:&mut usize, next:u128, cap:usize, Ghost(live):Ghost<Set<u128>>,
    Ghost(held):Ghost<nat>, Ghost(used):Ghost<nat>, Ghost(other):Ghost<nat>,
    Ghost(history):Ghost<Seq<u128>>, log:&mut Tracked<Log>) -> (wake:Ghost<Option<(u128,Waker)>>)
    requires btree_map_wf(old(q)), balanced(old(q)@,live,next,*old(free),held,cap),
        ordered_grants(old(q)@,live,next,history), old(queue)@.len() <= local,
        0 < used <= held, count(*old(counter)) <= cap,
        count(*old(counter)) == used + other + old(queue)@.len() + old(removed)@.len(),
    ensures btree_map_wf(final(q)), balanced(final(q)@,live,next,*final(free),(held-1) as nat,cap),
        ordered_grants(final(q)@,live,next,append(history,wake@)),
        delivered(old(q)@,*old(free),final(q)@,*final(free),live,wake@,old(log)@.calls,final(log)@.calls),
        count(*final(counter)) <= cap,
        count(*final(counter)) + 1 == used + other + final(queue)@.len() + final(removed)@.len(),
        final(slot).is_none(),
        if old(slot).is_some() && clean && local>0 && total>0 {
            count(*final(counter)) == count(*old(counter)) && final(queue)@.len()>0
                && final(queue)@.last() == old(slot).unwrap()
        } else {
            count(*final(counter)) + 1 == count(*old(counter)) && final(queue)@ == old(queue)@
        },
{
    let reusable = idle::take_reusable(slot,|_item:&T| -> (ok:bool) ensures ok == clean { clean });
    match reusable {
        Some(item) if idle::cache_enabled(local,total) => {
            idle::insert(queue,removed,local,|| -> (v:T) ensures v == item { item });
            assert((old(removed)@ + old(queue)@.push(item)).len() == (removed@ + queue@).len());
        },
        _ => capacity::release(counter),
    }
    let mut owned = None;
    handoff(q,&mut owned,free,next,cap,Ghost(live),Ghost(held),Ghost(history),log)
}

// Drop while waiting on the total line, with an owned origin permit. The
// two transitions are independent: either line can change before its cut.
fn cancel_total(origin: &mut BTreeMap<u128,Waker>, origin_free: &mut usize,
    origin_next: u128, origin_cap: usize, Ghost(origin_live): Ghost<Set<u128>>,
    Ghost(origin_held): Ghost<nat>, Ghost(origin_history): Ghost<Seq<u128>>,
    total: &mut BTreeMap<u128,Waker>, total_free: &mut usize, total_next: u128,
    total_cap: usize, Ghost(total_live): Ghost<Set<u128>>, Ghost(total_held): Ghost<nat>,
    Ghost(total_history): Ghost<Seq<u128>>, ticket: &mut Option<u128>,
    origin_log: &mut Tracked<Log>, total_log: &mut Tracked<Log>)
    -> (wakes: Ghost<(Option<(u128,Waker)>, Option<(u128,Waker)>)>)
    requires btree_map_wf(old(origin)), origin_held > 0,
        balanced(old(origin)@,origin_live,origin_next,*old(origin_free),origin_held,origin_cap),
        ordered_grants(old(origin)@,origin_live,origin_next,origin_history),
        btree_map_wf(old(total)),
        balanced(old(total)@,total_live,total_next,*old(total_free),total_held,total_cap),
        ordered_grants(old(total)@,total_live,total_next,total_history),
        old(ticket).is_some() ==> total_live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(origin)), btree_map_wf(final(total)), final(ticket).is_none(),
        balanced(final(origin)@,origin_live,origin_next,*final(origin_free),(origin_held-1) as nat,origin_cap),
        ordered_grants(final(origin)@,origin_live,origin_next,append(origin_history,wakes@.0)),
        delivered(old(origin)@,*old(origin_free),final(origin)@,*final(origin_free),
            origin_live,wakes@.0,old(origin_log)@.calls,final(origin_log)@.calls),
        balanced(final(total)@,advance(total_live,*old(ticket),None),total_next,*final(total_free),total_held,total_cap),
        ordered_grants(final(total)@,advance(total_live,*old(ticket),None),total_next,append(total_history,wakes@.1)),
        match *old(ticket) {
            None => wakes@.1.is_none() && final(total)@ == old(total)@ && *final(total_free) == *old(total_free)
                && final(total_log)@.calls == old(total_log)@.calls,
            Some(id) if old(total)@.contains_key(id) => wakes@.1.is_none()
                && final(total)@ == old(total)@.remove(id) && *final(total_free) == *old(total_free)
                && final(total_log)@.calls == old(total_log)@.calls,
            Some(id) => delivered(old(total)@,*old(total_free),final(total)@,*final(total_free),
                total_live.remove(id),wakes@.1,old(total_log)@.calls,final(total_log)@.calls),
        },
{
    let ghost mut total_wake = None::<(u128,Waker)>;
    if ticket.is_some() {
        let (_, wake) = grants::relinquish(total,ticket,total_free,total_next,total_cap,
            Ghost(total_live),Ghost(total_held),Ghost(total_history));
        proof { total_wake = wake; }
        grants::dispatch(wake,Ghost(old(total)@),total_log);
    }
    let mut owned = None;
    let first = handoff(origin,&mut owned,origin_free,origin_next,origin_cap,
        Ghost(origin_live),Ghost(origin_held),Ghost(origin_history),origin_log);
    Ghost((first@,total_wake))
}

// Even at zero budget a selected waiter completes. An unregistered
// arrival with budget can immediately take a stored credit.
fn redeem(q:&mut BTreeMap<u128,Waker>, next:&mut u128, ticket:&mut Option<u128>,
    free:&mut usize, observer:Waker, exhausted:bool, cap:usize,
    Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>, Ghost(history):Ghost<Seq<u128>>) -> (ready:bool)
    requires btree_map_wf(old(q)), balanced(old(q)@,live,*old(next),*old(free),held,cap),
        ordered_grants(old(q)@,live,*old(next),history),
        match *old(ticket) {
            Some(id)=>live.contains(id) && !old(q)@.contains_key(id),
            None=>*old(free)>0 && !exhausted,
        },
    ensures ready, final(ticket).is_none(), final(q)@ == old(q)@,
        ordered_grants(final(q)@,advance(live,*old(ticket),None),*final(next),history),
        *final(free) + (if old(ticket).is_none() {1int} else {0int}) == *old(free),
        balanced(final(q)@,advance(live,*old(ticket),None),*final(next),*final(free),held+1,cap),
{
    if grants::defer(*ticket,*free,exhausted) { return false; }
    grants::register(q,next,ticket,free,observer,cap,Ghost(live),Ghost(held),Ghost(history)).0
}

// A selected origin is usable even if its poll spends the last unit of
// budget. At the next lock cut, either take the total permit, register
// on a full line, or defer without joining the queue.
fn enter_total(origin:&mut BTreeMap<u128,Waker>, local_next:&mut u128, local_free:&mut usize,
    local_cap:usize, id:u128, first:Waker, Ghost(local_live):Ghost<Set<u128>>, Ghost(local_held):Ghost<nat>,
    total:&mut BTreeMap<u128,Waker>, next:&mut u128, free:&mut usize, cap:usize,
    observer:Waker, exhausted:bool, Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>,
    Ghost(local_history):Ghost<Seq<u128>>, Ghost(history):Ghost<Seq<u128>>)
    -> (out:(bool,Option<u128>))
    requires btree_map_wf(old(origin)), btree_map_wf(old(total)),
        balanced(old(origin)@,local_live,*old(local_next),*old(local_free),local_held,local_cap),
        local_live.contains(id), !old(origin)@.contains_key(id),
        ordered_grants(old(origin)@,local_live,*old(local_next),local_history),
        ordered_grants(old(total)@,live,*old(next),history),
        balanced(old(total)@,live,*old(next),*old(free),held,cap), *old(next)<u128::MAX || *old(free)>0,
    ensures balanced(final(origin)@,local_live.remove(id),*final(local_next),*final(local_free),local_held+1,local_cap),
        balanced(final(total)@,advance(live,None,out.1),*final(next),*final(free),if out.0 {held+1} else {held},cap),
        ordered_grants(final(origin)@,local_live.remove(id),*final(local_next),local_history),
        ordered_grants(final(total)@,advance(live,None,out.1),*final(next),history),
        out.0 == (*old(free)>0 && !exhausted), out.1.is_some() == (*old(free)==0),
        out.1.is_some() ==> *final(free)==0 && final(total)@.contains_pair(out.1.unwrap(),observer),
        !out.0 && out.1.is_none() ==> final(total)@==old(total)@ && *final(free)==*old(free),
{
    let mut selected = Some(id);
    let _ = redeem(origin,local_next,&mut selected,local_free,first,true,local_cap,
        Ghost(local_live),Ghost(local_held),Ghost(local_history));
    let mut ticket = None;
    if grants::defer(ticket,*free,exhausted) { return (false,ticket); }
    let (ready,_) = grants::register(total,next,&mut ticket,free,observer,cap,Ghost(live),Ghost(held),Ghost(history));
    (ready,ticket)
}
}
