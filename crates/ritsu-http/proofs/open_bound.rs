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

// Each account has its own unbounded serial space. A transfer moves a
// guard without issuing another serial. A refund still owns its serial
// until the guard drops, just like the old origin of a global victim.
struct Ledger {
    next: nat,
    live: Set<nat>,
}

impl Ledger {
    spec fn tracks<C>(self, c: C, limit: usize) -> bool {
        &&& forall|id:nat| self.live.contains(id) ==> id < self.next
        &&& self.live.len() == count(c) <= limit
    }

    spec fn issue(self, fresh: bool) -> Ledger {
        if fresh { Ledger { next: self.next + 1, live: self.live.insert(self.next) } }
        else { self }
    }

    spec fn retire(self, id: nat) -> Ledger {
        Ledger { next: self.next, live: self.live.remove(id) }
    }
}

proof fn start<C>(c: C, limit: usize)
    requires count(c) == 0,
    ensures (Ledger { next: 0, live: Set::empty() }).tracks(c,limit),
{}

proof fn charge<C>(l: Ledger, before: C, after: C, limit: usize, fresh: bool)
    requires l.tracks(before,limit), count(after) <= limit,
        count(after) == count(before) + if fresh {1int} else {0int},
    ensures l.issue(fresh).tracks(after,limit),
        fresh ==> !l.live.contains(l.next) && l.issue(fresh).live.contains(l.next),
{
    assert(!l.live.contains(l.next));
}

fn pair<C: Counter,T,P>(origin: &mut C, total: &mut C, local: usize, global: usize,
    same: impl FnOnce() -> Option<T>, any: impl FnOnce() -> Option<T>, place: impl FnOnce() -> P,
    Ghost(a): Ghost<Ledger>, Ghost(b): Ghost<Ledger>) -> (out: Opening<T,P>)
    requires a.tracks(*old(origin),local), b.tracks(*old(total),global),
        same.requires(()), any.requires(()), place.requires(()),
    ensures a.issue(out is New || out is Replace || out is Refund).tracks(*final(origin),local),
        b.issue(out is New).tracks(*final(total),global),
        match out {
            Opening::Same(t) => same.ensures((),Some(t)) && count(*old(origin)) == local,
            Opening::Blocked => same.ensures((),None) && count(*old(origin)) == local,
            Opening::New(p) => place.ensures((),p) && count(*old(origin)) < local && count(*old(total)) < global,
            Opening::Replace(t,p) => place.ensures((),p) && any.ensures((),Some(t)) && count(*old(total)) == global,
            Opening::Refund(p) => place.ensures((),p) && any.ensures((),None) && count(*old(total)) == global,
        },
{
    let first = reserve(origin,local,same);
    let out = complete(first,place,total,global,any);
    proof {
        charge(a,*old(origin),*origin,local,out is New || out is Replace || out is Refund);
        charge(b,*old(total),*total,global,out is New);
    }
    out
}

// The adapter must present the serial of the guard it consumes. It cannot
// be consumed again, even after later reservations (next never decreases).
fn retire<C: Counter>(c: &mut C, Ghost(limit): Ghost<usize>, Ghost(l): Ghost<Ledger>, Ghost(id): Ghost<nat>)
    requires l.tracks(*old(c),limit), l.live.contains(id),
    ensures l.retire(id).tracks(*final(c),limit), !l.retire(id).live.contains(id),
        l.retire(id).next == l.next, count(*final(c)) + 1 == count(*old(c)),
        (count(*final(c)) == 0) == (l.live == set![id]),
{
    proof { assert(l.live.len() > 0); }
    release(c);
    proof {
        if count(*c) == 0 {
            assert(l.retire(id).live =~= Set::<nat>::empty());
            assert(l.live =~= set![id]);
        }
    }
}

// One Arc per live Place, plus the map and possibly leases or waiters.
fn retain_account<C>(owners: usize, c: &C, Ghost(limit): Ghost<usize>, Ghost(l): Ghost<Ledger>)
    -> (keep: bool)
    requires l.tracks(*c,limit), owners >= 1 + l.live.len(),
    ensures !keep ==> count(*c) == 0 && l.live == Set::<nat>::empty(),
        owners > 1 ==> keep, owners == 1 ==> !keep,
{
    keep_account(owners)
}

// At the post-destruction cut the victim still owns its old serial.
// Serials are local to c; a different account can reuse the same number.
fn transfer<C: Counter,P>(origin: &mut P, replacement: P, c: &mut C,
    Ghost(limit): Ghost<usize>, Ghost(l): Ghost<Ledger>, Ghost(serial): Ghost<spec_fn(P) -> nat>)
    requires l.tracks(*old(c),limit), l.live.contains(serial(*old(origin))),
    ensures *final(origin) == replacement,
        l.retire(serial(*old(origin))).tracks(*final(c),limit),
        !l.retire(serial(*old(origin))).live.contains(serial(*old(origin))),
        forall|id:nat| id != serial(*old(origin)) ==>
            l.retire(serial(*old(origin))).live.contains(id) == l.live.contains(id),
        (count(*final(c)) == 0) == (l.live == set![serial(*old(origin))]),
{
    let displaced = rebind(origin,Some(replacement)).unwrap();
    retire(c,Ghost(limit),Ghost(l),Ghost(serial(displaced)));
}

// A close between the load and RMW can only improve the bound.
proof fn intervening_closes(observed: nat, actual: nat, limit: usize)
    requires actual <= observed < limit,
    ensures actual + 1 <= limit,
{}
}
