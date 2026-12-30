//! Induction at one address, not a snapshot of three atomics.
#![allow(dead_code)]
#[path = "../src/h2/ledger.rs"]
mod ledger;
#[path = "../src/h2/settlement.rs"]
mod settlement;
#[path = "support/budget_owners.rs"]
mod owners;
use ledger::{Amount, Counter, net, refunds};
use vstd::prelude::*;

fn main() {}

verus! {
// Slots include provisional claims during reservation and the base. A new
// claim appends a fresh slot; a retired slot remains zero forever.
spec fn total(live: Seq<usize>) -> nat
    decreases live.len(),
{
    if live.len() == 0 { 0 } else { total(live.drop_last()) + live.last() as nat }
}

fn candidate(used: usize, n: usize, limit: usize, Ghost(live): Ghost<Seq<usize>>)
    -> (r: Option<usize>)
    requires used == total(live), used <= limit,
    ensures match r {
        Some(next) => next == total(live.push(n)) && next <= limit,
        None => total(live) + n > limit,
    },
{
    assert(live.push(n).drop_last() =~= live);
    ledger::add(used, n, limit)
}

proof fn replace(live: Seq<usize>, i: int, keep: usize)
    requires 0 <= i < live.len(), keep <= live[i],
    ensures total(live.update(i, keep)) + (live[i] - keep) == total(live),
    decreases live.len(),
{
    let next = live.update(i, keep);
    if i == live.len() - 1 {
        assert(next.drop_last() =~= live.drop_last());
    } else {
        assert(next.drop_last() =~= live.drop_last().update(i, keep));
        replace(live.drop_last(), i, keep);
    }
}

// At the server release linearization point. The same delta is sent to
// used and (for output) queued; each has its own live sequence at its RMW.
fn reduce<C: Counter>(s: &mut C, u: &mut C, q: &mut C, a: &mut Amount, keep: usize,
    used: usize, limit: usize, Ghost(live): Ghost<Seq<usize>>, Ghost(i): Ghost<int>)
    requires used == total(live), used <= limit, 0 <= i < live.len(), live[i] == old(a).n,
        keep <= old(a).n, old(a).n <= net(*old(s)), old(a).n <= net(*old(u)),
        old(a).output ==> old(a).n <= net(*old(q)),
    ensures ({
        let delta = refunds(*final(s)).last();
        &&& delta <= used
        &&& used - delta == total(live.update(i, keep)) <= limit
        &&& final(a).n == keep
        &&& refunds(*final(u)).last() == delta
        &&& old(a).output ==> refunds(*final(q)).last() == delta
        &&& keep == 0 ==> live.update(i, keep)[i] == 0
    }),
{
    proof { replace(live, i, keep); }
    if keep == 0 {
        settlement::refund(s, u, q, a);
    } else {
        ledger::shrink(s, u, q, a, keep);
    }
}

// Every terminal path that invokes the destructor step has this balance.
fn retry<C: Counter>(s: &mut C, u: &mut C, q: &mut C, limit: usize, n: usize)
    requires 0 <= net(*old(s)), 0 <= net(*old(u)), 0 <= net(*old(q)),
    ensures net(*final(s)) == net(*old(s)), net(*final(u)) == net(*old(u)),
        net(*final(q)) == net(*old(q)),
{
    let attempt = ledger::reserve(s, u, q, limit, n, true);
    if let Ok(Some(mut a)) = settlement::grant(attempt) {
        assert(a.n == n && a.output);
        settlement::refund(s, u, q, &mut a);
    }
}
}
