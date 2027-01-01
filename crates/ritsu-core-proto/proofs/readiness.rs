// Whoever waits for a source gets the next edge. Verus reads src/readiness.rs as it is compiled.
//
// Proved for any number of threads and every interleaving:
//
// 1. Whenever the lock is free, a side with a waiter is not ready, unless an edge has changed the
//    word and has yet to take the lock. That edge takes the lock, and then all waiters.
// 2. Whenever the lock is free, WAITING is set exactly if the side has a waiter.
// 3. READY means the latest report has not been cleared. A successful clear must name
//    its generation; a same-side snapshot less than one counter period old cannot alias.
// 4. Each path that takes the lock leaves both sides like this when it ends the lock.
//
// Replaced here:
// - The atomic integer. Each exchange is proved to be a step of the rules below.
// - Successful std lock and guard drop are modelled by vstd exclusive acquisition and release.
//   Poison, panic and unwinding are outside this normal-return path.
// The guard contains the production waiter table and the ghost views of both words.
//
// Assumed: sequential consistency, which production asks for with SeqCst. Fewer than 2^27 edges
// during one operation, because the count starts again then. Requests count direct calls,
// not task service. The refusal sink accepts each value and returns. Not covered:
// source.rs, which has to try again after each refused wait. See docs/core-readiness-proof.md.
#![feature(allocator_ext, proc_macro_hygiene)]
#![allow(unused_imports, dead_code, unused_variables)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "support/requests.rs"]
mod delivery;
use std::task::Waker;
use vstd::prelude::{View as _, *};
use vstd::atomic::*;
use vstd::invariant::*;
use vstd::resource::map::{GhostMapAuth, GhostPointsTo};
use vstd::resource::ghost_var::*;
use vstd::resource::Loc;

verus! {
// Nothing is promised about it.
pub assume_specification<T>[ core::mem::drop::<T> ](what: T);

// None means that the event did not select this side. A selected but empty
// row is a real report with an empty batch, not a skipped report.
pub type Batch<W> = Option<(readiness::Side, readiness::Signs, Seq<W>)>;
pub open spec fn contents<W>(batch: Batch<W>) -> Seq<W> {
    match batch { Some((_, _, row)) => row, None => Seq::empty() }
}

pub open spec fn ready(w: u32) -> bool { w & 1 != 0 }
pub open spec fn waits(w: u32) -> bool { w & 8 != 0 }

pub open spec fn sticky(w: u32, n: u32) -> bool {
    &&& w & 2 != 0 ==> n & 2 != 0
    &&& w & 4 != 0 ==> n & 4 != 0
    &&& w & 16 != 0 ==> n & 16 != 0
}
pub open spec fn reported(w: u32, n: u32, signs: readiness::Signs) -> bool {
    &&& (n & 2 != 0) == (signs.closed || w & 2 != 0)
    &&& (n & 4 != 0) == (signs.urgent || w & 4 != 0)
    &&& (n & 16 != 0) == (signs.broken || w & 16 != 0)
}

// What the holder of the lock does with a side at the moment.
pub ghost enum Work {
    // WAITING is set exactly if somebody is in the row.
    Settled,
    // WAITING is set, but the waiter is not stored yet, or the last one has just gone.
    Open,
    // An edge has taken the row. READY and WAITING may both be set.
    Taken,
}
pub ghost struct View { pub row: nat, pub work: Work }

// One side. `edges` has the edges that saw WAITING and have yet to take the lock.
pub ghost struct Half {
    pub word: u32, pub view: View, pub edges: Set<nat>, pub made: nat,
    // Unlike made, the serial counts reports even when nobody was waiting.
    pub laps: nat, pub drained: nat,
    // Snapshot supplied to the last successful clear since the last report.
    pub clear: Option<u32>,
}

pub ghost enum Kind { Edge, NothingLeft(u32), Waiter, NoWaiter }
// What an exchange does to the word.
pub open spec fn acts(kind: Kind, word: u32, next: u32) -> bool {
    match kind {
        Kind::Edge => ready(next) && waits(next) == waits(word) && sticky(word, next)
            && next / 32 == (if word / 32 == 0x7ff_ffff { 0 } else { word / 32 + 1 }),
        Kind::NothingLeft(seen) => seen / 32 == word / 32 && next == word & !1,
        Kind::Waiter => !ready(word) && next == word | 8,
        Kind::NoWaiter => next == word & !8,
    }
}

impl Half {
    pub open spec fn serial(self) -> nat { self.laps * 0x800_0000 + (self.word / 32) as nat }
    pub open spec fn inv(self) -> bool {
        &&& self.drained <= self.serial()
        &&& !ready(self.word) && self.serial() > 0 ==> self.clear is Some && self.clear->0 / 32 == self.word / 32
        &&& ready(self.word) == (self.drained < self.serial())
        &&& self.view.work is Settled ==> (waits(self.word) <==> self.view.row > 0)
        &&& !(self.view.work is Settled) ==> waits(self.word)
        &&& self.view.work is Taken ==> self.view.row == 0
        &&& ready(self.word) && waits(self.word) ==> self.view.work is Taken || exists|e: nat| self.edges.contains(e)
        &&& forall|e: nat| #[trigger] self.edges.contains(e) ==> e < self.made
    }
    // The steps on the word.
    pub open spec fn can(self, kind: Kind) -> bool {
        match kind {
            Kind::Edge | Kind::NothingLeft(_) => true,
            Kind::Waiter => self.view.work is Settled,
            Kind::NoWaiter => self.view.row == 0,
        }
    }
    pub open spec fn next(self, kind: Kind, word: u32) -> Half {
        match kind {
            Kind::Edge => {
                let laps = if self.word / 32 == 0x7ff_ffff { self.laps + 1 } else { self.laps };
                if waits(self.word) {
                    Half { word, laps, clear: None, edges: self.edges.insert(self.made), made: self.made + 1, ..self }
                } else { Half { word, laps, clear: None, ..self } }
            },
            Kind::NothingLeft(seen) => Half { word, drained: self.serial(), clear: Some(seen), ..self },
            Kind::Waiter => Half { word, view: View { work: Work::Open, ..self.view }, ..self },
            Kind::NoWaiter => Half { word, view: View { row: 0, work: Work::Settled }, ..self },
        }
    }
    // The steps on the row, with the lock.
    pub open spec fn taken(self, e: nat) -> Half {
        Half { view: View { row: 0, work: if waits(self.word) { Work::Taken } else { Work::Settled } }, edges: self.edges.remove(e), ..self }
    }
    pub open spec fn changed(self, row: nat) -> Half {
        Half { view: View { row, work: if row == 0 && self.view.row > 0 { Work::Open } else { Work::Settled } }, ..self }
    }
}

// The first claim itself.
pub proof fn no_waiter_misses_an_edge(h: Half)
    requires h.inv(), h.view.work is Settled, h.view.row > 0,
    ensures waits(h.word), ready(h.word) ==> exists|e: nat| h.edges.contains(e),
{
}
// For every position of a settled row without an outstanding edge, the
// clearing attempt's snapshot (if from this history) postdates the report.
pub proof fn quiet_row(h: Half)
    requires h.inv(), h.view.work is Settled, h.view.row > 0, h.edges == Set::<nat>::empty(), h.serial() > 0,
    ensures h.clear is Some, h.drained == h.serial(),
        forall|start: Half| h.clear == Some(start.word) && #[trigger] start.serial() <= h.serial() < start.serial() + 0x800_0000
            ==> start.serial() == h.serial(),
{
    no_waiter_misses_an_edge(h);
    assert forall|start: Half| h.clear == Some(start.word) && #[trigger] start.serial() <= h.serial() < start.serial() + 0x800_0000
        implies start.serial() == h.serial() by {
        if start.serial() < h.serial() { assert(start.laps < h.laps); }
    }
}

// At the CAS, a newer report excludes a clear from this snapshot even across zero.
// If nobody has drained since the snapshot, registration cannot succeed either.
pub proof fn newer_report(snapshot: Half, now: Half, next: u32)
    requires now.inv(), snapshot.serial() < now.serial() < snapshot.serial() + 0x800_0000,
    ensures !acts(Kind::NothingLeft(snapshot.word), now.word, next),
        now.drained <= snapshot.serial() ==> ready(now.word) && !acts(Kind::Waiter, now.word, next),
{
    if snapshot.word / 32 == now.word / 32 { assert(now.laps > snapshot.laps); }
}

proof fn word_bits(w: u32)
    ensures sticky(w, w | 8), sticky(w, w & !8), sticky(w, w & !1),
        (w | 8) / 32 == w / 32, (w & !1) / 32 == w / 32, (w & !8) / 32 == w / 32,
        waits(w | 8), ready(w | 8) == ready(w), !ready(w & !1), waits(w & !1) == waits(w), !waits(w & !8), ready(w & !8) == ready(w),
{
    assert((w | 8) & 2 == w & 2 && (w & !8) & 2 == w & 2 && (w & !1) & 2 == w & 2
        && (w | 8) & 4 == w & 4 && (w & !8) & 4 == w & 4 && (w & !1) & 4 == w & 4
        && (w | 8) & 16 == w & 16 && (w & !8) & 16 == w & 16 && (w & !1) & 16 == w & 16) by(bit_vector);
    assert((w | 8) / 32 == w / 32 && (w & !1) / 32 == w / 32 && (w & !8) / 32 == w / 32) by(bit_vector);
    assert((w | 8) & 8 != 0 && ((w | 8) & 1 != 0) == (w & 1 != 0) && (w & !1) & 1 == 0 && ((w & !1) & 8 != 0) == (w & 8 != 0)
        && (w & !8) & 8 == 0 && ((w & !8) & 1 != 0) == (w & 1 != 0)) by(bit_vector);
}
proof fn kept(h: Half, kind: Kind, word: u32)
    requires h.inv(), h.can(kind), acts(kind, h.word, word),
    ensures h.next(kind, word).inv(), sticky(h.word, word),
        h.next(kind, word).serial() == (if kind is Edge { h.serial() + 1 } else { h.serial() }),
        h.next(kind, word).drained == (if kind is NothingLeft { h.serial() } else { h.drained }),
        h.edges.subset_of(h.next(kind, word).edges),
{
    word_bits(h.word);
    if kind is Edge && waits(h.word) { assert(h.next(kind, word).edges.contains(h.made)); }
}
// What an edge does to the word. `c`, `u` and `b` are its signs.
pub proof fn edge_bits(w: u32, sum: u32, c: u32, u: u32, b: u32)
    requires sum == if w < 0xffff_ffe0 { w + 32 } else { w - 0xffff_ffe0 }, c == 0 || c == 2, u == 0 || u == 4, b == 0 || b == 16,
    ensures ({
        let n = (((sum | 1) | c) | u) | b;
        &&& ready(n) && waits(n) == waits(w)
        &&& n / 32 == if w / 32 == 0x7ff_ffff { 0 } else { w / 32 + 1 }
        &&& (n & 2 != 0) == (c == 2 || w & 2 != 0)
        &&& (n & 4 != 0) == (u == 4 || w & 4 != 0)
        &&& (n & 16 != 0) == (b == 16 || w & 16 != 0)
    }),
{
    let n = (((sum | 1) | c) | u) | b;
    assert(n & 1 != 0 && (n & 8 != 0) == (w & 8 != 0)
        && (n & 2 != 0) == (c == 2 || w & 2 != 0)
        && (n & 4 != 0) == (u == 4 || w & 4 != 0)
        && (n & 16 != 0) == (b == 16 || w & 16 != 0)
        && n / 32 == if w / 32 == 0x7ff_ffff { 0u32 } else { add(w / 32, 1) }) by(bit_vector)
        requires n == (((sum | 1) | c) | u) | b, sum == if w < 0xffff_ffe0 { add(w, 32) } else { sub(w, 0xffff_ffe0) }, c == 0 || c == 2, u == 0 || u == 4, b == 0 || b == 16;
}

pub ghost struct Ids { pub word: int, pub view: Loc, pub edges: Loc }

// What a step takes along: the view of the side if the caller has the lock, and an edge that still
// has to take it.
pub tracked struct Hand { pub view: Option<GhostVar<View>>, pub edge: Option<GhostPointsTo<nat, ()>> }
impl Hand {
    pub proof fn empty() -> (tracked out: Hand) ensures out.view is None, out.edge is None { Hand { view: None, edge: None } }
    pub open spec fn has(self, k: Ids) -> bool { self.view is Some && self.view->0.id() == k.view }
    pub open spec fn may(self, kind: Kind, k: Ids) -> bool {
        match kind {
            Kind::Edge | Kind::NothingLeft(_) => true,
            Kind::Waiter => self.has(k) && self.view->0@.work is Settled,
            Kind::NoWaiter => self.has(k) && self.view->0@.row == 0,
        }
    }
    pub open spec fn did(self, kind: Kind, k: Ids, before: Hand, word: u32) -> bool {
        match kind {
            Kind::Edge => self.view == before.view && if waits(word) { self.edge is Some && self.edge->0.id() == k.edges } else { self.edge == before.edge },
            Kind::NothingLeft(seen) => self == before && seen / 32 == word / 32,
            Kind::Waiter => self.edge == before.edge && self.has(k) && self.view->0@ == (View { row: before.view->0@.row, work: Work::Open }),
            Kind::NoWaiter => self.edge == before.edge && self.has(k) && self.view->0@ == (View { row: 0, work: Work::Settled }),
        }
    }
}
}

pub mod waiters {
use super::*;
use super::sys::sync::atomic::{Kept, Shared};
pub use super::storage::{Number, Woken, Table};
use vstd::rwlock::WriteHandle;
verus! {
// Who has the lock has the views of both sides, and may take one step that changes no word.
pub tracked struct Hands {
    pub first: Option<GhostVar<View>>,
    pub second: Option<GhostVar<View>>,
    pub read: Kept,
    pub write: Kept,
    pub credit: Option<OpenInvariantCredit>,
}
impl Hands {
    pub open spec fn kept(self, side: int) -> Kept { if side == 0 { self.read } else { self.write } }
    pub open spec fn same_rest(self, before: Self, side: int) -> bool {
        self.of(1 - side) == before.of(1 - side) && self.read == before.read && self.write == before.write
    }
    // Its view belongs to its side.
    pub open spec fn has(self, side: int) -> bool { self.of(side) is Some && self.of(side)->0.id() == self.kept(side).constant().view }
    pub open spec fn of(self, side: int) -> Option<GhostVar<View>> { if side == 0 { self.first } else { self.second } }
    pub proof fn lend(tracked &mut self, side: int) -> (tracked out: Hand)
        requires 0 <= side < 2, old(self).of(side) is Some,
        ensures out.view == old(self).of(side), out.edge is None, final(self).same_rest(*old(self), side), final(self).of(side) is None, final(self).credit == old(self).credit,
    {
        if side == 0 { Hand { view: Some(self.first.tracked_take()), edge: None } } else { Hand { view: Some(self.second.tracked_take()), edge: None } }
    }
    pub proof fn back(tracked &mut self, side: int, tracked hand: Hand)
        requires 0 <= side < 2,
        ensures final(self).of(side) == hand.view, final(self).same_rest(*old(self), side), final(self).credit == old(self).credit,
    {
        if side == 0 { self.first = hand.view; } else { self.second = hand.view; }
    }
    // An edge that saw WAITING has the lock now.
    proof fn edge_comes(tracked &mut self, side: int, tracked hand: Hand)
        requires
            0 <= side < 2, old(self).has(side), old(self).credit is Some, old(self).of(side)->0@.work is Settled,
            hand.edge is Some, hand.edge->0.id() == old(self).kept(side).constant().edges,
        ensures final(self).same_rest(*old(self), side), final(self).has(side), final(self).of(side)->0@.row == 0,
        opens_invariants any
    {
        let tracked credit = self.credit.tracked_take();
        let tracked kept: Kept = if side == 0 { self.read } else { self.write };
        let tracked mut view = self.lend(side).view.tracked_unwrap();
        let tracked edge = hand.edge.tracked_unwrap();
        open_atomic_invariant_in_proof!(credit => kept => s => {
            s.view.agree(&view);
            edge.agree(&s.edges);
            let ghost e = edge.key();
            assert(s.half@.edges.contains(e));
            let ghost t = s.half@.taken(e);
            s.edges.delete_points_to(edge);
            assert(s.edges@.dom() =~= t.edges);
            s.view.update(&mut view, t.view);
            assert(t.inv());
            s.half = Ghost(t);
        });
        self.back(side, Hand { view: Some(view), edge: None });
    }
    // The table has another row than the view says.
    proof fn row_changes(tracked &mut self, side: int, row: nat)
        requires
            0 <= side < 2, old(self).has(side), old(self).credit is Some,
            old(self).of(side)->0@.work is Open && row > 0 || old(self).of(side)->0@.work is Settled && row <= old(self).of(side)->0@.row,
        ensures
            final(self).same_rest(*old(self), side), final(self).has(side), final(self).of(side)->0@.row == row,
            row > 0 ==> final(self).of(side)->0@.work is Settled,
        opens_invariants any
    {
        let tracked credit = self.credit.tracked_take();
        let tracked kept: Kept = if side == 0 { self.read } else { self.write };
        let tracked mut view = self.lend(side).view.tracked_unwrap();
        open_atomic_invariant_in_proof!(credit => kept => s => {
            s.view.agree(&view);
            let ghost t = s.half@.changed(row);
            assert(t.edges == s.half@.edges && t.word == s.half@.word);
            s.view.update(&mut view, t.view);
            assert(t.inv());
            s.half = Ghost(t);
        });
        self.back(side, Hand { view: Some(view), edge: None });
    }
}
// The rows, together with the lock.
pub struct Saved<T> { pub rows: T, pub hands: Tracked<Hands> }
pub type Policy<T> = spec_fn(Saved<T>) -> bool;
pub open spec fn policy<W>(a: Ids, b: Ids) -> Policy<Table<W>> {
    |t: Saved<Table<W>>| {
        let h = t.hands@;
        &&& h.has(0) && h.has(1) && h.read.constant() == a && h.write.constant() == b
        &&& h.first->0@.work is Settled && h.first->0@.row == t.rows.values(0).len()
        &&& h.second->0@.work is Settled && h.second->0@.row == t.rows.values(1).len()
    }
}
#[verifier::reject_recursive_types(T)]
pub struct MutexGuard<'a,T> {
    pub rows: T, pub hands: Tracked<Hands>, pub handle: WriteHandle<'a, Saved<T>, Policy<T>>,
}
impl<'a,W> MutexGuard<'a,Table<W>> {
    pub open spec fn row(&self, side: int) -> nat { self.rows.values(side).len() }
    pub open spec fn view(&self, side: int) -> View { self.hands@.of(side)->0@ }
    pub open spec fn is_whole(&self, a: Ids, b: Ids) -> bool {
        self.hands@.first is Some && self.hands@.first->0.id() == a.view && self.hands@.second is Some && self.hands@.second->0.id() == b.view
            && self.hands@.read.constant() == a && self.hands@.write.constant() == b
            && self.handle.rwlock().pred() == policy::<W>(a, b)
    }
    pub fn release(self, Ghost(a): Ghost<Ids>, Ghost(b): Ghost<Ids>)
        requires self.is_whole(a,b), self.is_settled(),
    {
        self.handle.release_write(Saved { rows: self.rows, hands: self.hands });
    }
    pub open spec fn is_settled_at(&self, side: int) -> bool { self.view(side).work is Settled && self.view(side).row == self.row(side) }
    pub open spec fn is_settled(&self) -> bool { self.is_settled_at(0) && self.is_settled_at(1) }
    pub open spec fn may_settle(&self, side: int) -> bool {
        self.is_settled_at(1 - side) && self.view(side).row == self.row(side) && (self.row(side) > 0 ==> self.view(side).work is Settled)
    }
    pub open spec fn may_step(&self) -> bool { self.hands@.credit is Some }
    // A waiter is announced and not stored yet.
    pub open spec fn is_open(&self, side: int) -> bool { self.is_settled_at(1 - side) && self.view(side).work is Open && self.may_step() }
    pub proof fn edge_has_come(tracked &mut self, side: int, tracked hand: Hand)
        requires
            0 <= side < 2, old(self).hands@.has(side), old(self).may_step(), old(self).is_settled_at(side),
            hand.edge is Some, hand.edge->0.id() == old(self).hands@.kept(side).constant().edges,
        ensures
            final(self).rows == old(self).rows, final(self).hands@.same_rest(old(self).hands@, side), final(self).hands@.has(side),
            final(self).handle == old(self).handle, final(self).view(side).row == 0,
        opens_invariants any
    { self.hands.borrow_mut().edge_comes(side, hand); }
    pub proof fn row_has_changed(tracked &mut self, side: int)
        requires
            0 <= side < 2, old(self).hands@.has(side), old(self).may_step(),
            old(self).view(side).work is Open && old(self).row(side) > 0 || old(self).view(side).work is Settled && old(self).row(side) <= old(self).view(side).row,
        ensures
            final(self).rows == old(self).rows, final(self).hands@.same_rest(old(self).hands@, side), final(self).hands@.has(side),
            final(self).handle == old(self).handle,
            final(self).view(side).row == final(self).row(side), final(self).row(side) > 0 ==> final(self).view(side).work is Settled,
        opens_invariants any
    {
        let ghost row = self.row(side);
        self.hands.borrow_mut().row_changes(side, row);
    }
    pub open spec fn same_but(&self, before: &Self, side: int) -> bool { self.handle == before.handle && self.hands@ == before.hands@ && self.row(1 - side) == before.row(1 - side) }
    pub open spec fn has_stored(&self, before: &Self, side: int) -> bool { self.same_but(before, side) && self.row(side) > 0 }
    pub fn is_empty(&self, side: super::readiness::Side) -> (out: bool)
        ensures out == (self.row(side as int) == 0),
    { self.rows.is_empty(side) }
    pub fn take_all(&mut self, side: super::readiness::Side) -> (out: Woken<W>)
        ensures final(self).same_but(old(self), side as int), final(self).row(side as int) == 0,
            out.values() == old(self).rows.values(side as int),
            final(self).rows.values(1 - side as int) == old(self).rows.values(1 - side as int),
    { self.rows.take_all(side) }
    pub fn remove(&mut self, side: super::readiness::Side, number: Number) -> (out: Option<W>)
        ensures final(self).same_but(old(self), side as int), final(self).row(side as int) <= old(self).row(side as int),
            final(self).rows.removed(&old(self).rows, side as int, number, out),
    { self.rows.remove(side, number) }
    pub fn put_alone(&mut self, side: super::readiness::Side, waiter: W) -> (out: Option<W>)
        ensures final(self).has_stored(old(self), side as int),
            final(self).rows.alone(&old(self).rows, side as int, waiter, out),
    { self.rows.put_alone(side, waiter) }
    pub fn put(&mut self, side: super::readiness::Side, number: Option<Number>, waiter: W) -> (out: (Number, Option<W>))
        ensures final(self).has_stored(old(self), side as int),
            final(self).rows.stored(&old(self).rows, side as int, number, waiter, out),
    { self.rows.put(side, number, waiter) }
}
}
}

pub mod sys {
use super::*;
#[verus_verify]
#[verus_spec(with Ghost(a): Ghost<Ids>, Ghost(b): Ghost<Ids>
    requires table.is_whole(a,b), table.is_settled())]
pub fn release<W>(table: waiters::MutexGuard<'_,storage::Table<W>>) {
    verus_exec_expr!(table.release(Ghost(a), Ghost(b)));
}
pub mod sync {
use super::super::*;
use super::super::waiters::*;
pub use super::super::waiters::MutexGuard;
use vstd::rwlock::RwLock;
verus! {
#[verifier::reject_recursive_types(T)]
pub struct Mutex<T> { inner: RwLock<Saved<T>, Policy<T>>, a: Ghost<Ids>, b: Ghost<Ids> }
impl<W> Mutex<Table<W>> {
    pub closed spec fn guards(&self, a: Ids, b: Ids) -> bool {
        self.a@ == a && self.b@ == b && self.inner.pred() == policy::<W>(a,b)
    }
    pub fn lock(&self) -> (out: Result<MutexGuard<'_,Table<W>>, ()>)
        requires exists|a: Ids, b: Ids| #[trigger] self.guards(a,b),
        ensures out is Ok, out->Ok_0.is_settled(), out->Ok_0.may_step(), forall|a: Ids, b: Ids| #[trigger] self.guards(a, b) ==> out->Ok_0.is_whole(a, b),
    {
        let (saved, handle) = self.inner.acquire_write();
        let tracked mut hands = saved.hands.get();
        let tracked credit = create_open_invariant_credit();
        proof { hands.credit = Some(credit); }
        Ok(MutexGuard { rows: saved.rows, hands: Tracked(hands), handle })
    }
    pub fn new(table: Saved<Table<W>>, Ghost(a): Ghost<Ids>, Ghost(b): Ghost<Ids>) -> (out: Self)
        requires policy::<W>(a,b)(table),
        ensures out.guards(a, b),
    { Mutex { inner: RwLock::new(table, Ghost(policy::<W>(a,b))), a: Ghost(a), b: Ghost(b) } }
}
}
// Rust signatures for the unchecked Default impl only. The proof starts at start().
impl<W> Default for Mutex<Table<W>> { fn default() -> Self { unimplemented!() } }
pub mod atomic {
use super::*;
verus! {
pub enum Ordering { SeqCst }
pub tracked struct Shared { pub word: PermissionU32, pub view: GhostVarAuth<View>, pub edges: GhostMapAuth<nat, ()>, pub half: Ghost<Half> }
pub struct Rule;
impl InvariantPredicate<Ids, Shared> for Rule {
    open spec fn inv(k: Ids, s: Shared) -> bool {
        &&& s.word.id() == k.word && s.view.id() == k.view && s.edges.id() == k.edges
        &&& s.half@.inv() && s.half@.word == s.word.value() && s.half@.view == s.view@ && s.half@.edges == s.edges@.dom()
    }
}
pub type Kept = &'static AtomicInvariant<Ids, Shared, Rule>;
pub struct AtomicU32 { pub bits: PAtomicU32, pub shared: Tracked<Kept> }
impl AtomicU32 {
    pub open spec fn k(&self) -> Ids { self.shared@.constant() }
    pub open spec fn is_sound(&self) -> bool { self.k().word == self.bits.id() }
    // At the start nobody waits and nothing is ready. The view goes to the mutex.
    pub fn make() -> (out: (Self, Tracked<GhostVar<View>>, Tracked<Kept>))
        ensures out.2@.constant() == out.0.k(), out.0.is_sound(), out.1@.id() == out.0.k().view, out.1@@ == (View { row: 0, work: Work::Settled }),
    {
        let (bits, Tracked(word)) = PAtomicU32::new(0);
        let ghost view = View { row: 0, work: Work::Settled };
        let tracked (auth, mine) = GhostVarAuth::new(view);
        let tracked (edges, none) = GhostMapAuth::new(Map::<nat, ()>::empty());
        let ghost half = Half { word: 0, view, edges: Set::empty(), made: 0, laps: 0, drained: 0, clear: None };
        let ghost ids = Ids { word: bits.id(), view: auth.id(), edges: edges.id() };
        proof {
            assert(0u32 & 1 == 0 && 0u32 & 8 == 0) by(bit_vector);
            assert(edges@.dom() =~= half.edges);
        }
        let tracked shared = AtomicInvariant::new(ids, Shared { word, view: auth, edges, half: Ghost(half) }, 0);
        let tracked kept = vstd::modes::tracked_static_ref(shared);
        (AtomicU32 { bits, shared: Tracked(kept) }, Tracked(mine), Tracked(kept))
    }
    pub fn load(&self, order: Ordering) -> u32
        requires self.is_sound(),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => { out = self.bits.load(Tracked(&s.word)); });
        out
    }
    fn exchange(&self, seen: u32, next: u32, Tracked(hand): Tracked<&mut Hand>, Ghost(kind): Ghost<Kind>) -> (out: Result<u32, u32>)
        requires self.is_sound(), old(hand).may(kind, self.k()), acts(kind, seen, next),
        ensures match out {
            Ok(before) => before == seen && final(hand).did(kind, self.k(), *old(hand), seen),
            Err(_) => *final(hand) == *old(hand),
        },
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            out = self.bits.compare_exchange(Tracked(&mut s.word), seen, next);
            proof {
                if out is Ok {
                    let ghost h = s.half@;
                    let ghost t = h.next(kind, next);
                    if kind is Waiter || kind is NoWaiter {
                        let tracked mut view = hand.view.tracked_take();
                        s.view.agree(&view);
                        kept(h, kind, next);
                        s.view.update(&mut view, t.view);
                        hand.view = Some(view);
                    } else { kept(h, kind, next); }
                    if kind is Edge && waits(seen) {
                        assert(!s.edges@.contains_key(h.made)) by { if h.edges.contains(h.made) { } }
                        let tracked edge = s.edges.insert(h.made, ());
                        hand.edge = Some(edge);
                        assert(s.edges@.dom() =~= t.edges);
                    }
                    s.half = Ghost(t);
                }
            }
        });
        out
    }
}
}
impl AtomicU32 { pub fn new(_: u32) -> Self { unimplemented!() } }
#[verus_verify]
impl AtomicU32 {
    #[verus_spec(out =>
        with Tracked(hand): Tracked<&mut Hand>, Ghost(kind): Ghost<Kind>
        requires self.is_sound(), old(hand).may(kind, self.k()), acts(kind, seen, next),
        ensures match out {
            Ok(before) => before == seen && final(hand).did(kind, self.k(), *old(hand), seen),
            Err(_) => *final(hand) == *old(hand),
        })]
    pub fn compare_exchange(&self, seen: u32, next: u32, won: Ordering, lost: Ordering) -> Result<u32, u32> {
        verus_exec_expr!(self.exchange(seen, next, Tracked(hand), Ghost(kind)))
    }
}
}
}}

verus! {
// At a fixed registration cut both batches partition the rows. A repeated detach
// without an intervening registration cannot return any of those entries again.
fn detach_both<W>(table: &mut storage::Table<W>, first: readiness::Side, second: readiness::Side)
    requires first != second,
    ensures final(table).values(0).len() == 0, final(table).values(1).len() == 0,
{
    let a = table.take_all(first);
    let b = table.take_all(second);
    assert(a.values() == old(table).values(first as int));
    assert(b.values() == old(table).values(second as int));
    let again = table.take_all(first);
    assert(again.values().len() == 0);
}

// A source at the start. So what the functions of readiness.rs require can be had.
fn start<W>(initial: std::num::NonZeroU32) -> (out: ([sys::sync::atomic::AtomicU32; 2], sys::sync::Mutex<waiters::Table<W>>))
    ensures out.0[0].is_sound(), out.0[1].is_sound(), out.1.guards(out.0[0].k(), out.0[1].k()),
{
    let (read, Tracked(first), Tracked(for_read)) = sys::sync::atomic::AtomicU32::make();
    let (write, Tracked(second), Tracked(for_write)) = sys::sync::atomic::AtomicU32::make();
    let table = waiters::Saved {
        rows: storage::Table::empty(initial),
        hands: Tracked(waiters::Hands { first: Some(first), second: Some(second), read: for_read, write: for_write, credit: None }),
    };
    let table = sys::sync::Mutex::new(table, Ghost(read.k()), Ghost(write.k()));
    ([read, write], table)
}
}

#[path = "../../ritsu/src/core/source/key.rs"]
mod key;

verus! {
// Start an operation on the first report. Between its empty result and
// clear, deliver `distance` more reports to the still empty row.
fn delayed_clear(distance: u32) -> (park: bool)
    requires 0 < distance <= 0x800_0000,
    ensures park == (distance == 0x800_0000),
{
    let signs = readiness::Signs { closed: false, urgent: false, broken: false };
    assert(0u32 & 8 == 0) by(bit_vector);
    let first = readiness::after_edge(0, signs);
    let seen = readiness::snapshot(first).unwrap();
    let mut word = first;
    let mut i = 0u32;
    while i < distance
        invariant i <= distance <= 0x800_0000, ready(word), !waits(word),
            word / 32 == (if i < 0x7ff_ffff { i + 1 } else { i - 0x7ff_ffff }),
        decreases distance - i,
    {
        word = readiness::after_edge(word, signs);
        i += 1;
    }
    let current = match readiness::after_nothing_left(word, seen) {
        Some(next) => next,
        None => word,
    };
    assert(!ready(word & !1u32)) by(bit_vector);
    readiness::with_waiter(current).is_some()
}

// Even an otherwise short TCP transfer cannot justify clearing a reported end.
fn short_read(seen: readiness::Seen, count: usize, asked: usize) {
    let short = readiness::is_short(count, asked);
    let trusted = seen.trusts_short();
    assert(short && trusted ==> count > 0 && count < asked && count < 1073741824
        && seen.bits() & 2 == 0 && seen.bits() & 4 == 0);
}

// Exact first alias for a delayed event when the same slot is occupied again.
fn delayed_event(number: u64, slot: u32, distance: u64) -> (accepted: bool)
    requires number < key::NUMBERS, slot < 0x100_0000, 0 < distance <= key::NUMBERS,
    ensures accepted == (distance == key::NUMBERS),
{
    let event = key::encode(number, slot);
    let decoded = key::slot(event);
    let current = key::matches(event, number);
    assert(decoded == slot && current && event != u64::MAX);
    let mut live = number;
    let mut i = 0u64;
    while i < distance
        invariant i <= distance <= key::NUMBERS, number < key::NUMBERS, live < key::NUMBERS,
            live == (if number + i < key::NUMBERS { number + i } else { number + i - key::NUMBERS }),
        decreases distance - i,
    {
        live = key::next(live);
        i += 1;
    }
    key::matches(event, live)
}
}

#[path = "../../ritsu/src/core/waiters.rs"]
mod storage;

mod numbered {
use super::storage::{absent, found, Number, Table};
use super::readiness::Side;
use vstd::prelude::*;
verus! {
spec fn ordered<W>(q: Seq<(Number, W)>, high: u64) -> bool {
    &&& forall|i: int| 0 <= i < q.len() ==> (#[trigger] q[i]).0.ticket_id() <= high
    &&& forall|i: int, j: int| #![trigger q[i], q[j]] 0 <= i < j < q.len() ==> q[i].0.ticket_id() < q[j].0.ticket_id()
}

// A ticket from this row that has already left. The reserved short number
// cannot have been issued while the table is still inline.
spec fn stale<W>(t: &Table<W>, s: int, n: Number) -> bool {
    &&& n.ticket_id() <= t.high(s).ticket_id()
    &&& *t is Few ==> n.ticket_id() < u32::MAX
    &&& absent(t.entries(s), n)
}

proof fn erased<W>(q: Seq<(Number, W)>, i: int, high: u64, n: Number)
    requires ordered(q, high), 0 <= i < q.len(),
    ensures ordered(q.remove(i), high), absent(q, n) ==> absent(q.remove(i), n),
        absent(q.remove(i), q[i].0),
{
    let r = q.remove(i);
    assert forall|j: int| 0 <= j < r.len() implies (#[trigger] r[j]).0.ticket_id() <= high
        && r[j].0.ticket_id() != q[i].0.ticket_id() && (absent(q, n) ==> r[j].0.ticket_id() != n.ticket_id()) by {
        if j < i { assert(r[j] == q[j]); } else { assert(r[j] == q[j + 1]); }
    }
    assert forall|a: int, b: int| #![trigger r[a], r[b]] 0 <= a < b < r.len() implies r[a].0.ticket_id() < r[b].0.ticket_id() by {
        if a < i { assert(r[a] == q[a]); } else { assert(r[a] == q[a + 1]); }
        if b < i { assert(r[b] == q[b]); } else { assert(r[b] == q[b + 1]); }
    }
}

fn initial<W>(first: std::num::NonZeroU32, side: Side) {
    let t = Table::<W>::empty(first);
    let ghost s = side as int;
    assert(ordered(t.entries(s), t.high(s).ticket_id()));
}

// A real ticket becomes stale on detach, including the first long ticket.
fn issued<W>(t: &mut Table<W>, side: Side, w: W) -> (ticket: Number)
    requires old(t).high(side as int).ticket_id() < u64::MAX,
    ensures stale(final(t), side as int, ticket),
        ticket.ticket_id() == old(t).high(side as int).ticket_id() + 1,
{
    let (n, replaced) = t.put(side, None, w);
    assert(replaced.is_none());
    let _ = t.take_all(side);
    n
}

enum Action<W> { Put(Option<Number>, W), Alone(W), Remove(Number), Edge }

// Induction over arbitrary serialized mutations. The opposite side may
// promote this row too, but cannot change its entries or high-water mark.
fn step<W>(t: &mut Table<W>, side: Side, other: Side, n: Number, action: Action<W>)
    requires side != other,
        ordered(old(t).entries(side as int), old(t).high(side as int).ticket_id()),
        old(t).high(side as int).ticket_id() < u64::MAX,
    ensures ordered(final(t).entries(side as int), final(t).high(side as int).ticket_id()),
        stale(old(t), side as int, n) ==> stale(final(t), side as int, n),
        stale(old(t), other as int, n) ==> stale(final(t), other as int, n),
        final(t).same(old(t), other as int),
{
    let ghost s = side as int;
    let ghost q = t.entries(s);
    let ghost high = t.high(s).ticket_id();
    match action {
        Action::Put(ticket, w) => {
            let (id, replaced) = t.put(side, ticket, w);
            assert(stale(old(t), s, n) && ticket == Some(n) ==> replaced.is_none() && id.ticket_id() > n.ticket_id());
            if replaced.is_some() {
                let ghost i = choose|i: int| #[trigger] found(q, id, i)
                    && q[i].1 == replaced.unwrap() && t.entries(s) == q.update(i, (q[i].0, w));
                assert forall|j: int| 0 <= j < q.len() implies (#[trigger] t.entries(s)[j]).0 == q[j].0 by {
                    if i == j {}
                }
            } else {
                assert(id.ticket_id() > high);
            }
        },
        Action::Alone(w) => {
            let _ = t.put_alone(side, w);
            proof {
                if q.len() > 0 {
                    erased(q, q.len() - 1, high, n);
                    assert(q.remove(q.len() - 1) =~= q.drop_last());
                }
            }
        },
        Action::Remove(id) => {
            let removed = t.remove(side, id);
            assert(stale(old(t), s, id) ==> removed.is_none() && t.entries(s) == q);
            if removed.is_some() {
                proof {
                    let i = choose|i: int| #[trigger] found(q, id, i) && q[i].1 == removed.unwrap()
                        && t.entries(s) == q.remove(i);
                    erased(q, i, high, n);
                    assert(stale(t, s, id) || (*t is Few && id.ticket_id() >= u32::MAX));
                }
            }
        },
        Action::Edge => { let _ = t.take_all(side); },
    }
}
}
}

#[path = "../../ritsu/src/core/readiness.rs"]
mod readiness;

// One selected source, including both sides of a close. Other events and
// timers can append further suffixes without changing these positions.
#[verus_spec(
    with Tracked(read): Tracked<&mut Ghost<Batch<Waker>>>, Tracked(write): Tracked<&mut Ghost<Batch<Waker>>>, Tracked(log): Tracked<&mut delivery::Log>
    requires source.is_sound(),
    ensures final(log).calls == old(log).calls + old(out)@ + contents(final(read)@) + contents(final(write)@),
        final(read)@ is Some <==> readable, final(write)@ is Some <==> writable,
)]
fn edge_calls(source: &readiness::Readiness<Waker>, readable: bool, writable: bool,
              signs: readiness::Signs, out: &mut Vec<Waker>) {
    proof_with! { Tracked(read), Tracked(write) }
    source.report(readable, writable, signs, out);
    proof_with! { Tracked(log) }
    delivery::requests::deliver(out);
    proof! { assert(log.calls =~= old(log).calls + old(out)@ + contents(read@) + contents(write@)); }
}

fn main() {}

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}
