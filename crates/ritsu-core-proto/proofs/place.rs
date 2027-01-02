// Which queue gets a task whose source has an event. Verus reads src/place.rs as it is compiled.
//
// Proved for up to 64 workers, any lengths and any limits, also if what the caller has read is out
// of date:
//
// 1. Each task gets exactly one queue, which exists, and only the length of that one grows, by one.
// 2. The choice is the rule of docs/task-core-queues.md, `chosen` below. Without a home that is the
//    shortest queue of a candidate, and of equal ones the first from the own worker upwards.
// 3. A worker that was read as asleep or in a long turn gets nothing, unless it is the one that places
//    the tasks. Nobody is woken for that reason.
// 4. After a batch no queue that got a task is longer than the limit allows, plus one task, or than the
//    shortest one plus one. That is for one batch and for the lengths that it was given. Several
//    workers that place at the same time do not see each other.
//
// 5. assign appends at a fresh (group, index), preserving all earlier slots in this batch.
// 6. scatter consumes the complete drain into the group multiset.
// Not covered here: runtime.rs reading the lengths and telling the workers. A queue can
// be closed or its worker asleep by then. Lengths of 2^32 - 1 do not grow any more.
// scripts/place-proof.py changes place.rs to wrong rules.
#![feature(proc_macro_hygiene)]
#![allow(unused_imports, dead_code)]
use vstd::prelude::*;
use vstd::multiset::Multiset;
use vstd::std_specs::iter::IteratorSpec;
verus! {
spec fn contents<T>(g:Seq<Vec<T>>) -> Multiset<T>
    decreases g.len(),
{
    if g.len() == 0 { Multiset::empty() } else { contents(g.drop_last()).add(g.last()@.to_multiset()) }
}
proof fn append<T>(a:Seq<Vec<T>>, b:Seq<Vec<T>>, k:int, t:T)
    requires a.len() == b.len(), 0 <= k < a.len(), b[k]@ == a[k]@.push(t),
        forall|j:int| 0 <= j < a.len() && j != k ==> #[trigger] b[j] == a[j],
    ensures contents(b) =~= contents(a).insert(t),
    decreases a.len(),
{
    broadcast use {vstd::multiset::group_multiset_axioms, vstd::seq_lib::to_multiset_build};
    if k == a.len()-1 { assert(a.drop_last() =~= b.drop_last()); }
    else {
        assert(b.last() == a.last());
        append(a.drop_last(),b.drop_last(),k,t);
    }
}
proof fn advance<T>(a:Seq<Vec<T>>, b:Seq<Vec<T>>, s:Seq<T>, rest:Seq<T>, t:T)
    requires contents(b) == contents(a).insert(t), s == seq![t] + rest,
    ensures contents(b).add(rest.to_multiset()) =~= contents(a).add(s.to_multiset()),
{
    broadcast use {vstd::multiset::group_multiset_axioms, vstd::seq_lib::group_to_multiset_ensures};
    vstd::seq_lib::lemma_multiset_commutative(seq![t],rest);
}
proof fn finish<T>(a:Seq<Vec<T>>, rest:Seq<T>)
    requires rest.len() == 0,
    ensures contents(a).add(rest.to_multiset()) =~= contents(a),
{
    broadcast use vstd::multiset::group_multiset_axioms;
    rest.to_multiset_ensures();
}

pub open spec fn bit(set: u64, w: int) -> bool { 0 <= w < 64 && set & (1u64 << w as u64) != 0 }
// How far a worker is from `me`, counted upwards.
pub open spec fn steps(me: int, w: int, n: int) -> int { if w >= me { w - me } else { w - me + n } }
// Among the candidates less than `upto` steps away, the first of those with the shortest queue.
pub open spec fn is_first(lengths: Seq<u32>, may: u64, me: int, upto: int, best: int) -> bool {
    let n = lengths.len() as int;
    &&& 0 <= best < n && bit(may, best) && steps(me, best, n) < upto
    &&& forall|w: int| 0 <= w < n && #[trigger] bit(may, w) && steps(me, w, n) < upto ==>
        lengths[best] < lengths[w] || lengths[best] == lengths[w] && steps(me, best, n) <= steps(me, w, n)
}
pub open spec fn counted(length: u32) -> u32 { if length < u32::MAX { (length + 1) as u32 } else { length } }
}
#[path = "../../ritsu/src/core/place.rs"]
mod place;
use place::*;
verus! {
impl Limits {
    // The rule: more than num/den times the shortest one, and slack more.
    pub open spec fn exceeded(self, length: int, shortest: int) -> bool {
        length * self.den > self.num * shortest + self.slack * self.den
    }
}
impl Batch {
    pub open spec fn same(&self, old: &Batch) -> bool {
        self.worker() == old.worker() && self.limits() == old.limits() && (forall|w: int| self.sleeps(w) == old.sleeps(w)) && forall|w: int| self.may(w) == old.may(w)
    }
}
// The rule in words of docs/task-core-queues.md.
pub open spec fn chosen(b: &Batch, lengths: Seq<u32>, home: Option<usize>) -> int {
    match home {
        None => b.first(),
        Some(h) => {
            let wanted = if b.may(h as int) { h as int } else { b.worker() };
            if (b.may(h as int) || b.sleeps(h as int)) && !b.limits().exceeded(lengths[wanted] as int, lengths[b.first()] as int) { wanted } else { b.first() }
        },
    }
}
proof fn products_fit(l: Limits, length: u32, shortest: u32)
    ensures length * l.den <= 0xffff_ffff * 0xffff, l.num * shortest <= 0xffff * 0xffff_ffff, l.slack * l.den <= 0xffff * 0xffff,
{
    assert(length * l.den <= 0xffff_ffff * 0xffff) by(nonlinear_arith) requires length <= 0xffff_ffffu32, l.den <= 0xffffu16;
    assert(l.num * shortest <= 0xffff * 0xffff_ffff) by(nonlinear_arith) requires shortest <= 0xffff_ffffu32, l.num <= 0xffffu16;
    assert(l.slack * l.den <= 0xffff * 0xffff) by(nonlinear_arith) requires l.slack <= 0xffffu16, l.den <= 0xffffu16;
}
proof fn candidate_bits(asleep: u64, stuck: u64, me: u64)
    requires me < 64,
    ensures forall|w: int| 0 <= w < 64 ==> #[trigger] bit(!(asleep | stuck) | (1u64 << me), w) == (w == me || !bit(asleep, w) && !bit(stuck, w)),
{
    assert forall|w: int| 0 <= w < 64 implies #[trigger] bit(!(asleep | stuck) | (1u64 << me), w) == (w == me || !bit(asleep, w) && !bit(stuck, w)) by {
        let v = w as u64;
        assert(((!(asleep | stuck) | (1u64 << me)) & (1u64 << v) != 0) == (v == me || asleep & (1u64 << v) == 0 && stuck & (1u64 << v) == 0)) by(bit_vector)
            requires v < 64u64, me < 64u64;
    }
}
}
verus! {
// Induct on assignments, tracking any earlier occupied position. Its index is
// relative to the group, not to the saturating estimate used to choose a queue.
fn preserves_slot<T>(b: &mut Batch, home: Option<usize>, lengths: &mut [u32],
    groups: &mut [Vec<T>], task: T, Ghost(q): Ghost<int>, Ghost(k): Ghost<int>)
    requires old(b).fits(old(lengths)@), old(groups).len() == old(lengths).len(),
        home is Some ==> home->0 < old(lengths).len(),
        0 <= q < old(groups).len(), 0 <= k < old(groups)@[q].len(),
    ensures final(b).fits(final(lengths)@), final(groups).len() == final(lengths).len(),
        q < final(groups).len(), k < final(groups)@[q].len(),
        final(groups)@[q]@[k] == old(groups)@[q]@[k],
        ({ let i = chosen(old(b), old(lengths)@, home);
           let n = old(groups)@[i].len() as int;
           &&& 0 <= i < final(groups).len() && n < final(groups)@[i].len()
           &&& (q, k) != (i, n)
           &&& final(groups)@[i]@[n] == task
        }),
{
    b.assign(home, lengths, groups, task);
}

// What follows for a whole batch. `homes` has the homes in order.
pub fn place_all(batch: &mut Batch, homes: &Vec<Option<usize>>, lengths: &mut [u32]) -> (out: Vec<usize>)
    requires old(batch).fits(old(lengths)@), forall|i: int| 0 <= i < homes.len() && #[trigger] homes[i] is Some ==> homes[i]->0 < old(lengths).len(),
    ensures
        // Each task gets one queue, and a worker that slept or was stuck gets none, unless it is the one that places them.
        out.len() == homes.len(), final(lengths).len() == old(lengths).len(),
        forall|i: int| 0 <= i < out.len() ==> #[trigger] out[i] < old(lengths).len() && old(batch).may(out[i] as int),
        // No queue got too long by this batch.
        forall|w: int| 0 <= w < old(lengths).len() ==> final(lengths)[w] == old(lengths)[w] || #[trigger] even(final(batch), final(lengths)@, w),
{
    let mut out = Vec::new();
    let mut i = 0;
    let ghost n = lengths.len();
    while i < homes.len()
        invariant i <= homes.len(), out.len() == i, n == old(lengths).len(), lengths.len() == n, batch.fits(lengths@),
            batch.same(old(batch)), batch.all() == old(batch).all(),
            forall|i: int| 0 <= i < homes.len() && #[trigger] homes[i] is Some ==> homes[i]->0 < n,
            forall|j: int| 0 <= j < out.len() ==> #[trigger] out[j] < n && batch.may(out[j] as int),
            forall|w: int| 0 <= w < n ==> lengths[w] == old(lengths)[w] || #[trigger] even(batch, lengths@, w),
        decreases homes.len() - i,
    {
        let ghost before = lengths@;
        let ghost earlier = *batch;
        let q = batch.place(homes[i], lengths);
        proof {
            assert(earlier.may(q as int));
            assert(before[earlier.first()] <= lengths[batch.first()]) by { assert(earlier.may(batch.first())); }
            assert forall|w: int| 0 <= w < n implies lengths[w] == old(lengths)[w] || #[trigger] even(batch, lengths@, w) by {
                grows(batch.limits(), before[earlier.first()] as int, lengths[batch.first()] as int);
                if w != q { assert(even(&earlier, before, w) || before[w] == old(lengths)[w]); }
            }
        }
        out.push(q);
        i += 1;
    }
    out
}
// At most one more than the limit allows, or than the shortest one has.
pub open spec fn even(b: &Batch, lengths: Seq<u32>, w: int) -> bool {
    lengths[w] <= lengths[b.first()] + 1 || !b.limits().exceeded(lengths[w] - 1, lengths[b.first()] as int)
}
proof fn grows(l: Limits, small: int, large: int)
    requires small <= large,
    ensures l.num * small <= l.num * large,
{ assert(l.num * small <= l.num * large) by(nonlinear_arith) requires small <= large, l.num >= 0; }
}
fn main() {}
