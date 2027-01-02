//! The busy scan up to the stalled owner, under visible stable turn samples.
#[path = "crates/ritsu-core-proto/src/runtime/patrol.rs"]
mod patrol;
use vstd::prelude::*;
use vstd::arithmetic::div_mod::*;
type Instant = u64;
fn main() {}

verus! {

spec fn slot(me: int, n: int, i: int) -> int {
    if me + i < n { me + i } else { me + i - n }
}

fn peer_at(me: usize, count: usize, offset: usize) -> (out: usize)
    requires 2 <= count <= 64, me < count, 1 <= offset < count,
    ensures out < count, out == slot(me as int, count as int, offset as int),
{
    let out = /* CYCLIC */;
    proof {
        let sum = me as int + offset as int;
        let n = count as int;
        if sum < n {
            lemma_small_mod(sum as nat, n as nat);
        } else {
            lemma_mod_add_multiples_vanish((sum - n) as int, n);
            assert(sum % n == (sum - n) % n);
            lemma_small_mod((sum - n) as nat, n as nat);
        }
    }
    out
}

spec fn misses(seen: Seq<Option<u32>>, turns: Seq<u32>, me: int, end: nat) -> nat
    decreases end,
{
    if end == 0 { 0 } else {
        let p = slot(me, turns.len() as int, end as int);
        misses(seen, turns, me, (end - 1) as nat) + if seen[p] == Some(turns[p]) { 0nat } else { 1nat }
    }
}

proof fn initial_budget(seen: Seq<Option<u32>>, turns: Seq<u32>, me: int, end: nat)
    ensures misses(seen, turns, me, end) <= end,
    decreases end,
{
    if end > 0 {
        initial_budget(seen, turns, me, (end - 1) as nat);
    }
}

proof fn prime_row(seen: Seq<Option<u32>>, turns: Seq<u32>, me: int, end: nat, i: int)
    requires 0 <= me < turns.len(), seen.len() == turns.len(), 1 <= i < turns.len(), end < turns.len(),
        seen[slot(me, turns.len() as int, i)] != Some(turns[slot(me, turns.len() as int, i)]),
    ensures misses(seen, turns, me, end) == misses(seen.update(slot(me, turns.len() as int, i),
        Some(turns[slot(me, turns.len() as int, i)])), turns, me, end) + if i <= end { 1nat } else { 0nat },
    decreases end,
{
    if end > 0 {
        prime_row(seen, turns, me, (end - 1) as nat, i);
        let n = turns.len() as int;
        let p = slot(me, n, i);
        let q = slot(me, n, end as int);
        assert(0 <= p < n && 0 <= q < n);
        assert(p == q <==> i == end);
    }
}

fn scan(seen: &mut Vec<Option<u32>>, turns: &[u32], asleep: &[bool], me: usize, end: usize, idle: bool) -> (attempt: bool)
    requires !idle, 2 <= turns.len() <= 64, me < turns.len(), 1 <= end < turns.len(),
        old(seen).len() == turns.len(), asleep.len() == turns.len(),
        !asleep@[slot(me as int, turns.len() as int, end as int)],
    ensures final(seen).len() == old(seen).len(),
        attempt ==> old(seen)@[slot(me as int, turns.len() as int, end as int)]
            == Some(turns@[slot(me as int, turns.len() as int, end as int)]),
        !attempt ==> misses(final(seen)@, turns@, me as int, end as nat)
            < misses(old(seen)@, turns@, me as int, end as nat),
{
    let mut offset = 1;
    while offset <= end
        invariant !idle, 2 <= turns.len() <= 64, me < turns.len(), 1 <= offset <= end,
            1 <= end < turns.len(), seen@ == old(seen)@, seen.len() == turns.len(),
            asleep.len() == turns.len(), !asleep@[slot(me as int, turns.len() as int, end as int)],
        decreases end + 1 - offset,
    {
        let peer = peer_at(me, turns.len(), offset);
        /* PATROL */
        proof {
            assert(offset < end);
            assert(seen@ =~= old(seen)@);
        }
        offset += 1;
    }
    assert(false);
    false
}

// One credit per due look; early exits consume credit without observing the owner.
proof fn absent_attempts(history: Seq<Seq<Option<u32>>>, turns: Seq<u32>, me: int, end: nat)
    requires history.len() > 0,
        forall|i: int| 0 <= i < history.len() - 1 ==> #[trigger] misses(history[i + 1], turns, me, end)
            < misses(history[i], turns, me, end),
    ensures history.len() - 1 <= end,
{
    initial_budget(history[0], turns, me, end);
    decrease_from_first(history, turns, me, end);
}

// A change can replace the whole observation history; no global monotone
// order on helper indices is assumed. The caller must supply the cuts at
// changes of responsibility or loss of stability between helper and owner.
struct Interval {
    history: Seq<Seq<Option<u32>>>,
    turns: Seq<u32>,
    helper: int,
    owner_offset: nat,
}

spec fn no_attempt(s: Interval, d: nat) -> bool {
    &&& s.history.len() > 0
    &&& 1 <= s.owner_offset <= d + 1
    &&& forall|i: int| 0 <= i < s.history.len() - 1 ==>
        #[trigger] misses(s.history[i + 1], s.turns, s.helper, s.owner_offset)
            < misses(s.history[i], s.turns, s.helper, s.owner_offset)
}

spec fn failed_looks(intervals: Seq<Interval>) -> nat
    decreases intervals.len(),
{
    if intervals.len() == 0 { 0 } else {
        failed_looks(intervals.drop_last()) + (intervals.last().history.len() - 1) as nat
    }
}

// m cuts give at most m+1 intervals. The next due look beyond this
// failed-look budget must attempt, provided those intervals supply the looks.
proof fn finite_handoffs(intervals: Seq<Interval>, d: nat, m: nat)
    requires intervals.len() <= m + 1,
        forall|i: int| 0 <= i < intervals.len() ==> #[trigger] no_attempt(intervals[i], d),
    ensures failed_looks(intervals) <= (m + 1) * (d + 1),
{
    interval_sum(intervals, d);
    assert(intervals.len() * (d + 1) <= (m + 1) * (d + 1)) by(nonlinear_arith)
        requires intervals.len() <= m + 1, {};
}

proof fn interval_sum(intervals: Seq<Interval>, d: nat)
    requires forall|i: int| 0 <= i < intervals.len() ==> #[trigger] no_attempt(intervals[i], d),
    ensures failed_looks(intervals) <= intervals.len() * (d + 1),
    decreases intervals.len(),
{
    if intervals.len() > 0 {
        let prefix = intervals.drop_last();
        assert forall|i: int| 0 <= i < prefix.len() implies #[trigger] no_attempt(prefix[i], d) by {};
        interval_sum(prefix, d);
        let s = intervals.last();
        assert(no_attempt(intervals[intervals.len() - 1], d));
        absent_attempts(s.history, s.turns, s.helper, s.owner_offset);
        assert((prefix.len() + 1) * (d + 1) == prefix.len() * (d + 1) + d + 1) by(nonlinear_arith);
    }
}

proof fn decrease_from_first(history: Seq<Seq<Option<u32>>>, turns: Seq<u32>, me: int, end: nat)
    requires history.len() > 0,
        forall|i: int| 0 <= i < history.len() - 1 ==> #[trigger] misses(history[i + 1], turns, me, end)
            < misses(history[i], turns, me, end),
    ensures misses(history.last(), turns, me, end) + history.len() - 1 <= misses(history[0], turns, me, end),
    decreases history.len(),
{
    if history.len() > 1 {
        let prefix = history.drop_last();
        assert forall|i: int| 0 <= i < prefix.len() - 1 implies #[trigger] misses(prefix[i + 1], turns, me, end)
            < misses(prefix[i], turns, me, end) by {};
        decrease_from_first(prefix, turns, me, end);
        let i = history.len() - 2;
        assert(prefix.last() == history[i] && history.last() == history[i + 1]);
        assert(misses(history[i + 1], turns, me, end) < misses(history[i], turns, me, end));
    }
}

}
