#![feature(proc_macro_hygiene)]
#[path = "../src/capacity_steps.rs"]
mod steps;
#[path = "../src/idle_steps.rs"]
mod idle;
use std::collections::VecDeque;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
// Partition one counter into occupied leases, idle entries and detached
// streams. A transferred stream and its successor share one place.
spec fn valid<C>(c: C, limit: usize, leases: nat, used: nat, queued: nat, closing: nat) -> bool {
    &&& used <= leases <= limit
    &&& count(c) == used + queued + closing
    &&& count(c) <= limit
}

proof fn empty<C>(c: C, limit: usize)
    requires count(c) == 0,
    ensures valid(c,limit,0,0,0,0),
{}

fn take<C,T>(c: &C, queue: &mut VecDeque<T>, removed: &mut Vec<T>, expired: impl Fn(&T) -> bool,
    Ghost(limit): Ghost<usize>, Ghost(leases): Ghost<nat>, Ghost(used): Ghost<nat>, Ghost(other): Ghost<nat>)
    -> (out: Option<T>)
    requires valid(*c,limit,leases,used,other + old(queue)@.len(),old(removed)@.len()), used < leases,
        forall|i:int| 0 <= i < old(queue)@.len() ==> expired.requires((&old(queue)@[i],)),
    ensures valid(*c,limit,leases,used + if out.is_some() {1nat} else {0nat},
        other + final(queue)@.len(),final(removed)@.len()),
{
    idle::expire(queue,removed,expired);
    idle::checkout(queue)
}

fn open<C: Counter,T>(c: &mut C, limit: usize, victim: impl FnOnce() -> Option<T>,
    Ghost(leases): Ghost<nat>, Ghost(used): Ghost<nat>, Ghost(queued): Ghost<nat>, Ghost(closing): Ghost<nat>)
    -> (out: Reservation<T>)
    requires valid(*old(c),limit,leases,used,queued,closing), used < leases,
        victim.requires(()), forall|t:Option<T>| victim.ensures((),t) ==> (t.is_some() == (queued > 0)),
    ensures match out {
        Reservation::Fresh => valid(*final(c),limit,leases,used+1,queued,closing),
        Reservation::Transfer(_) => queued > 0 && valid(*final(c),limit,leases,used+1,(queued-1) as nat,closing),
        Reservation::Wait => closing > 0 && valid(*final(c),limit,leases,used,queued,closing),
    },
{
    reserve(c,limit,victim)
}

fn put<C,T>(c: &C, queue: &mut VecDeque<T>, removed: &mut Vec<T>, item: T, max_idle: usize,
    Ghost(limit): Ghost<usize>, Ghost(leases): Ghost<nat>, Ghost(used): Ghost<nat>, Ghost(other): Ghost<nat>)
    requires max_idle > 0, old(queue)@.len() <= max_idle, used > 0,
        valid(*c,limit,leases,used,other + old(queue)@.len(),old(removed)@.len()),
    ensures valid(*c,limit,leases,(used-1) as nat,other + final(queue)@.len(),final(removed)@.len()),
{
    idle::insert(queue, removed, max_idle, || item);
    proof { assert((old(removed)@ + old(queue)@.push(item)).len() == (removed@ + queue@).len()); }
}

fn detach<C,T>(c: &C, queue: &mut VecDeque<T>,
    Ghost(limit): Ghost<usize>, Ghost(leases): Ghost<nat>, Ghost(used): Ghost<nat>,
    Ghost(other): Ghost<nat>, Ghost(closing): Ghost<nat>) -> (out: Option<T>)
    requires valid(*c,limit,leases,used,other + old(queue)@.len(),closing),
    ensures valid(*c,limit,leases,used,other + final(queue)@.len(),closing + if out.is_some() {1nat} else {0nat}),
{
    evict(queue)
}

fn close<C: Counter>(c: &mut C, Ghost(limit): Ghost<usize>, Ghost(leases): Ghost<nat>,
    Ghost(used): Ghost<nat>, Ghost(queued): Ghost<nat>, Ghost(closing): Ghost<nat>)
    requires valid(*old(c),limit,leases,used,queued,closing), closing > 0,
    ensures valid(*final(c),limit,leases,used,queued,(closing-1) as nat),
{
    release(c);
}

fn abandon<C: Counter>(c: &mut C, Ghost(limit): Ghost<usize>, Ghost(leases): Ghost<nat>,
    Ghost(used): Ghost<nat>, Ghost(queued): Ghost<nat>, Ghost(closing): Ghost<nat>)
    requires valid(*old(c),limit,leases,used,queued,closing), used > 0,
    ensures valid(*final(c),limit,leases,(used-1) as nat,queued,closing),
{
    release(c);
}

// A close between the load and RMW can only improve the bound.
proof fn intervening_closes(observed: nat, actual: nat, limit: usize)
    requires actual <= observed < limit,
    ensures actual + 1 <= limit,
{}
}
