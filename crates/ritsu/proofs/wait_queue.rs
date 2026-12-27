use vstd::prelude::*;
#[path = "../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::{book,detach,extract,first,forward,next_ticket,refresh,withdraw};

verus! {
spec fn fresh<W>(queue: Map<u128,W>, next:u128) -> bool {
    forall|i:u128| #[trigger] queue.contains_key(i) ==> i < next
}

// The map interface must insert at a fresh key and remove by identity.
// This proof does not cover the standard B-tree implementation.
proof fn register_then_cancel<W>(before:Map<u128,W>,id:u128,next:u128,value:W)
    requires fresh(before,id), next == id + 1,
    ensures
        !before.contains_key(id),
        fresh(before.insert(id,value),next),
        before.insert(id,value).remove(id) == before,
{
    assert(before.insert(id,value).remove(id) =~= before);
}

fn cancellation<W>(removed:Option<W>, Ghost(pending):Ghost<Map<u128,W>>, Ghost(ticket):Ghost<u128>)
    -> (transfer:bool)
    requires removed.is_some() == pending.contains_key(ticket),
        removed.is_some() ==> removed.unwrap() == pending[ticket],
    ensures transfer == !pending.contains_key(ticket),
{
    forward(removed.is_some())
}
}
fn main(){}
use std::collections::BTreeMap;
use vstd::std_specs::btree::*;
use vstd::std_specs::iter::IteratorSpec;
use vstd::laws_cmp::obeys_cmp;


verus! {
// One user replaces its waker then cancels. Whether selection or
// withdrawal wins, the second waiter receives exactly one grant.
fn race<W>(initial: W, replacement: W, survivor: W, cancel_first: bool)
    -> (out:(W,W,W))
    ensures out == (initial,replacement,survivor),
{
    let mut pending = BTreeMap::<u128,W>::new();
    let mut next = 0u128;
    assert(fresh(pending@,next));
    let first = book(&mut pending, &mut next, initial);
    let second = book(&mut pending, &mut next, survivor);
    let prev = match refresh(&mut pending, first, replacement) {Ok(v)=>v,Err(v)=> {assert(false);v}};
    let removed = if cancel_first {
        let prior = withdraw(&mut pending, first);
        let owed = forward(prior.is_some()); assert(!owed);
        prior.unwrap()
    } else {
        let (id, callback) = extract(&mut pending).unwrap();
        assert(id == first);
        let prior = withdraw(&mut pending, first);
        let owed = forward(prior.is_some()); assert(owed);
        callback
    };
    assert(pending@ =~= Map::<u128,W>::empty().insert(second, survivor));
    assert(pending@.contains_key(second));
    assert(removed == replacement);
    let (id, wake) = extract(&mut pending).unwrap();
    assert(id == second);
    assert(pending@ =~= Map::<u128,W>::empty());
    let extra = extract(&mut pending);
    assert(extra.is_none());
    (prev,removed,wake)
}

fn broadcast_boundary<W>(original: W, later: W) -> (out:(W,W))
    ensures out == (original,later),
{
    let mut live = BTreeMap::<u128,W>::new();
    let mut next = 0u128;
    assert(fresh(live@,next));
    let id = book(&mut live, &mut next, original);
    let mut batch = detach(&mut live);
    assert(fresh(live@,next));
    let successor = book(&mut live, &mut next, later);
    let stale = withdraw(&mut live,id);
    assert(stale.is_none());
    let (selected,wake) = extract(&mut batch).unwrap();
    assert(selected == id);
    let current = withdraw(&mut live,successor).unwrap();
    (wake,current)
}
}

verus! {
spec fn selected_prefix<W>(q:Map<u128,W>,live:Set<u128>)->bool {
    // Detached grants form a prefix of the remaining live tickets,
    // even if a selected recipient has not polled or observed its wake.
    forall|i:u128,j:u128| #[trigger] live.contains(i) && #[trigger] q.contains_key(j)
        && !q.contains_key(i) ==> i<j
}
}
