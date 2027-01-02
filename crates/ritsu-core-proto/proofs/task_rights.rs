// Who owns the cells of a task. Verus reads src/task/rights.rs and src/state.rs as they are.
//
// Proved for any number of threads and every interleaving of the operations on the word:
// each function that makes an access has the only permission for that cell, and has given
// it up before the operation that hands the cell to somebody else.
//
// Also what the cells hold: while the handle waits there is a waker to call, and whoever ends
// the task gets it exactly then. After the end the stage holds the output, and whoever ends a
// task without a handle gets it to drop it. `rings` and `has_output` stand for that, for any type.
//
// The steps of the handle and of the end, `wait`, `forget` and `end`: the handle waits only with a
// waker in its cell, and the end returns what lies there, once. Whoever has seen that the task
// is done gets the output at the next poll, because that never changes again.
// scripts/rights-proof.py changes rights.rs to wrong rules. All are refused.
//
// Replaced here, because Verus has no model of them:
// - src/task/cell.rs. The access is a PCell with its permission in place of an UnsafeCell.
//   `Owned::new` requires that permission, and this is the obligation of its callers.
// - src/task/word.rs. The three operations of an atomic integer are those of PAtomicU32.
//
// Assumed: sequential consistency, which production asks for with SeqCst. A caller of
// `side`, `reclaim` and `detach` passes the token and side of the same task. Production
// compares the address. Not covered: src/task.rs, with the pin, the destruction in place,
// unwinding and the count of Arc: so not that the waker is called and the output dropped by
// whoever got them. Elsewhere a permission can be dropped, so a leak is not found.
#![feature(proc_macro_hygiene)]
#![allow(unused_imports, dead_code, unused_variables)]
use vstd::prelude::*;
use vstd::atomic::*;
use vstd::cell::pcell::{PCell, PointsTo};
use vstd::cell::CellId;
use vstd::invariant::*;
use vstd::resource::ghost_var::*;
use vstd::resource::map::{GhostMapAuth, GhostPersistentPointsTo};
use vstd::resource::Loc;

#[path = "../../ritsu/src/core/state.rs"]
mod state;
use state::*;

verus! {
// Definitions for the contracts in src/state.rs.
pub open spec fn change_of(op: Op) -> Change {
    match op {
        Op::Wake => Change::Set(1),
        Op::Abort => Change::Set(9),
        Op::Begin => Change::Add(1),
        Op::Pause => Change::Clear(2),
        Op::Finish => Change::Add(2),
        Op::Join => Change::Set(32),
        Op::Leave => Change::Clear(32),
        Op::Detach => Change::Clear(48),
    }
}
pub open spec fn may_begin(old: u32) -> bool { old & 7 == 1 }
pub open spec fn gains_right(old: u32) -> bool { old & 7 == 0 }
pub open spec fn changed(change: Change, old: u32) -> u32 {
    match change {
        Change::Set(bits) => old | bits,
        Change::Clear(bits) => old & !bits,
        Change::Add(bits) => if old + bits > u32::MAX { (old + bits - 0x1_0000_0000) as u32 } else { (old + bits) as u32 },
    }
}

pub open spec fn bit(word: u32, bits: u32) -> bool { word & bits != 0 }

// What each operation does to each bit. Everything below uses only these facts.
proof fn bits(w: u32)
    requires w < 64,
    ensures
        ({let n = w | 1; n < 64 && bit(n,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        ({let n = w | 9; n < 64 && bit(n,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        w & 7 == 1 ==> ({let n = (w + 1) as u32; n < 64 && !bit(n,1) && bit(n,2) && !bit(n,4) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        ({let n = w & !2; n < 64 && bit(n,1)==bit(w,1) && !bit(n,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        bit(w,2) && !bit(w,4) ==> ({let n = (w + 2) as u32; n < 64 && bit(n,1)==bit(w,1) && !bit(n,2) && bit(n,4) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        ({let n = w | 32; n < 64 && bit(n,1)==bit(w,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && bit(n,32)}),
        ({let n = w & !32; n < 64 && bit(n,1)==bit(w,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && !bit(n,32)}),
        ({let n = w & !48; n < 64 && bit(n,1)==bit(w,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && !bit(n,16) && !bit(n,32)}),
        (w & 7 == 0) == (!bit(w,1) && !bit(w,2) && !bit(w,4)),
        (w & 7 == 1) == (bit(w,1) && !bit(w,2) && !bit(w,4)),
{
    assert(w < 64 ==> ({let n = w | 1; n < 64 && n&1!=0 && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 ==> ({let n = w | 9; n < 64 && n&1!=0 && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 && w & 7 == 1 ==> ({let n = add(w, 1); n < 64 && n&1==0 && n&2!=0 && n&4==0 && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 ==> ({let n = w & !2; n < 64 && (n&1!=0)==(w&1!=0) && n&2==0 && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 && w&2!=0 && w&4==0 ==> ({let n = add(w, 2); n < 64 && (n&1!=0)==(w&1!=0) && n&2==0 && n&4!=0 && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 ==> ({let n = w | 32; n < 64 && (n&1!=0)==(w&1!=0) && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && n&32!=0})) by(bit_vector);
    assert(w < 64 ==> ({let n = w & !32; n < 64 && (n&1!=0)==(w&1!=0) && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && n&32==0})) by(bit_vector);
    assert(w < 64 ==> ({let n = w & !48; n < 64 && (n&1!=0)==(w&1!=0) && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && n&16==0 && n&32==0})) by(bit_vector);
    assert((w & 7 == 0) == (w&1==0 && w&2==0 && w&4==0)) by(bit_vector);
    assert((w & 7 == 1) == (w&1!=0 && w&2==0 && w&4==0)) by(bit_vector);
}


#[verifier::exec_allows_no_decreases_clause]
pub fn broken() -> ! { loop { } }

// What the cells of a task hold, for any type. A client says what it means for its own types.
pub type Rings<W> = spec_fn(W) -> bool;
// The stage holds the output.
pub uninterp spec fn has_output<S>(stage: S) -> bool;

// What the handle knows. Nobody else changes it.
pub ghost struct View { pub alive: bool, pub waiting: bool, pub taken: bool, pub out: bool }

// The task has ended. That never changes again, so this can be kept.
pub type Ended = GhostPersistentPointsTo<(), ()>;

// What a caller has in its hands during an operation.
pub tracked struct Purse<S, W> {
    pub stage: Option<PointsTo<S>>,
    pub run: Option<GhostVar<bool>>,
    pub waker: Option<PointsTo<W>>,
    pub view: Option<GhostVar<View>>,
    pub ended: Option<Ended>,
}
impl<S, W> Purse<S, W> {
    pub open spec fn is_empty(self) -> bool { self.stage is None && self.run is None && self.waker is None && self.view is None && self.ended is None }
    pub proof fn empty() -> (tracked out: Self) ensures out.is_empty() { Purse { stage: None, run: None, waker: None, view: None, ended: None } }
}
}

pub mod cell {
use super::*;
verus! {
pub struct Cell<T> { pub place: PCell<T> }
// What leaves an access when it ends.
pub tracked struct Rest<T> { pub access: Option<PointsTo<T>>, pub run: Option<GhostVar<bool>> }
// The exclusive access. `run` is there while the task runs.
pub struct Owned<'a, T> { pub cell: &'a Cell<T>, pub rest: Tracked<Rest<T>> }
pub struct Token<W> { pub waker: Tracked<Option<PointsTo<W>>>, pub view: Tracked<Option<GhostVar<View>>> }
pub tracked struct Rights<W> { pub waker: Option<PointsTo<W>>, pub view: Option<GhostVar<View>> }

pub fn address<T>(of: &T) -> usize { 0 }
// The closure made `after` from `before`.
#[verifier::prophetic]
pub open spec fn did<T, R, F: FnOnce(&mut T) -> R>(access: F, before: T, after: T, out: R) -> bool {
    exists|value: &mut T| *value == before && *final(value) == after && #[trigger] access.ensures((value,), out)
}
impl<'a, T> Owned<'a, T> {
    pub open spec fn value(&self) -> T { *self.rest@.access->0.value() }
    pub open spec fn is_whole(&self) -> bool { self.rest@.access is Some && self.rest@.access->0.id() == self.cell.place.id() }
    // The access ends with the call, and nothing of the right changes. The value is what the
    // closure makes of it.
    pub fn with<R, F: FnOnce(&mut T) -> R>(&mut self, access: F) -> (out: R)
        requires old(self).is_whole(), forall|value: &mut T| *value == old(self).value() ==> #[trigger] access.requires((value,)),
        ensures final(self).cell == old(self).cell, final(self).rest@.run == old(self).rest@.run,
            final(self).is_whole(), did(access, old(self).value(), final(self).value(), out),
    {
        let tracked mut perm = self.rest.borrow_mut().access.tracked_take();
        let out = access(self.cell.place.borrow_mut(Tracked(&mut perm)));
        proof { self.rest.borrow_mut().access = Some(perm); }
        out
    }
}
// Short uses of `with`. Here they do to the cell what the closure in cell.rs does there.
impl<'a, T> Owned<'a, T> {
    pub fn set(&mut self, value: T)
        requires old(self).is_whole(),
        ensures final(self).cell == old(self).cell, final(self).rest@.run == old(self).rest@.run, final(self).is_whole(), final(self).value() == value,
    {
        let tracked mut perm = self.rest.borrow_mut().access.tracked_take();
        *self.cell.place.borrow_mut(Tracked(&mut perm)) = value;
        proof { self.rest.borrow_mut().access = Some(perm); }
    }
}
impl<'a, K> Owned<'a, Option<K>> {
    pub fn replace(&mut self, value: Option<K>) -> (out: Option<K>)
        requires old(self).is_whole(),
        ensures final(self).cell == old(self).cell, final(self).rest@.run == old(self).rest@.run, final(self).is_whole(), final(self).value() == value, out == old(self).value(),
    {
        let mut out = value;
        let tracked mut perm = self.rest.borrow_mut().access.tracked_take();
        core::mem::swap(self.cell.place.borrow_mut(Tracked(&mut perm)), &mut out);
        proof { self.rest.borrow_mut().access = Some(perm); }
        out
    }
    pub fn holds<F: FnOnce(&K) -> bool>(&mut self, test: F) -> (out: bool)
        requires old(self).is_whole(), forall|value: &K| #[trigger] test.requires((value,)),
        ensures final(self).cell == old(self).cell, final(self).rest@.run == old(self).rest@.run, final(self).is_whole(), final(self).value() == old(self).value(),
            out ==> old(self).value() is Some && test.ensures((&old(self).value()->0,), true),
    {
        let tracked mut perm = self.rest.borrow_mut().access.tracked_take();
        let out = match self.cell.place.borrow(Tracked(&perm)) {
            Some(value) => test(value),
            None => false,
        };
        proof { self.rest.borrow_mut().access = Some(perm); }
        out
    }
}
}

#[verus_verify]
impl<T> Cell<T> {
    #[verus_spec(out => with -> access: Tracked<PointsTo<T>> ensures access@.id() == out.place.id())]
    pub fn new(value: T) -> Self {
        let (place, made) = PCell::new(value);
        proof_decl! { let tracked access = made.get(); }
        proof_with! {|= Tracked(access)}
        Cell { place }
    }
}
#[verus_verify]
impl<'a, T> Owned<'a, T> {
    // The one condition that every maker of an access has to meet.
    #[verus_spec(out =>
        with Tracked(access): Tracked<PointsTo<T>>, Tracked(run): Tracked<Option<GhostVar<bool>>>
        requires access.id() == cell.place.id(),
        ensures out.cell == cell, out.rest@.access == Some(access), out.rest@.run == run)]
    pub fn new(cell: &'a Cell<T>) -> Self {
        verus_exec_expr!(Owned { cell, rest: Tracked(Rest { access: Some(access), run }) })
    }
    #[verus_spec(out => with -> rest: Tracked<Rest<T>> ensures rest@ == self.rest@)]
    pub fn end(self) {
        let Self { rest, .. } = self;
        proof_decl! { let tracked rest = rest.get(); }
        proof_with! {|= Tracked(rest)}
        ()
    }
}
#[verus_verify]
impl<W> Token<W> {
    #[verus_spec(out => with Tracked(view): Tracked<GhostVar<View>> ensures out.view@ == Some(view), out.waker@ is None)]
    pub fn new() -> Self { verus_exec_expr!(Token { waker: Tracked(None), view: Tracked(Some(view)) }) }
    // Take out what the handle owns, for an operation.
    #[verus_spec(out => with -> rights: Tracked<Rights<W>> ensures rights@.waker == self.waker@, rights@.view == self.view@)]
    pub fn open(self) -> Self {
        let Self { waker, view } = self;
        proof_decl! { let tracked rights = Rights { waker: waker.get(), view: view.get() }; }
        proof_with! {|= Tracked(rights)}
        verus_exec_expr!(Token { waker: Tracked(None), view: Tracked(None) })
    }
    // The same token after an operation.
    #[verus_spec(out => with Tracked(waker): Tracked<Option<PointsTo<W>>>, Tracked(view): Tracked<GhostVar<View>>
        ensures out.view@ == Some(view), out.waker@ == waker)]
    pub fn renew(self) -> Self { verus_exec_expr!(Token { waker: Tracked(waker), view: Tracked(Some(view)) }) }
}
}

pub mod word {
use super::*;
use super::cell::*;
verus! {
#[verifier::reject_recursive_types(W)]
pub ghost struct Ids<W> { pub rings: Rings<W>, pub word: AtomicCellId, pub stage: CellId, pub waker: CellId, pub run: Loc, pub view: Loc, pub ended: Loc }
pub tracked struct Shared<S, W> {
    pub word: PermissionU32,
    pub run: GhostVarAuth<bool>,
    pub view: GhostVarAuth<View>,
    // Here while nobody has them.
    pub free: Option<GhostVar<bool>>,
    pub stage: Option<PointsTo<S>>,
    pub waker: Option<PointsTo<W>>,
    // The end took the waker.
    pub given: Ghost<bool>,
    pub ends: GhostMapAuth<(), ()>,
    pub ended: Option<Ended>,
}
pub struct Rules;
impl<S, W> InvariantPredicate<Ids<W>, Shared<S, W>> for Rules {
    open spec fn inv(k: Ids<W>, s: Shared<S, W>) -> bool { s.word.id() == k.word && s.holds(k, s.word.value()) }
}
impl<S, W> Shared<S, W> {
    pub open spec fn holds(self, k: Ids<W>, w: u32) -> bool {
        let s = self;
        let v = s.view@;
        &&& s.run.id() == k.run && s.view.id() == k.view
        &&& s.ends.id() == k.ended && s.ends@.contains_key(()) == bit(w,4)
        &&& s.ended is Some == bit(w,4) && (s.ended is Some ==> s.ended->0.id() == k.ended)
        &&& w < 64
        &&& !(bit(w,2) && bit(w,4))
        &&& s.run@ == bit(w,2)
        &&& s.free is Some == !bit(w,2)
        &&& s.free is Some ==> s.free->0.id() == k.run
        &&& v.alive == bit(w,16) && v.waiting == bit(w,32)
        // A handle that came too late has set the bit and still has its waker.
        &&& v.waiting ==> v.alive && (v.out ==> v.taken)
        &&& v.taken ==> bit(w,4) && v.alive
        &&& v.out ==> v.alive
        &&& s.stage is Some == (!bit(w,2) && (bit(w,4) ==> v.alive && !v.taken))
        &&& s.stage is Some ==> s.stage->0.id() == k.stage
        &&& s.waker is Some == (v.alive && !v.out && !s.given@)
        &&& s.waker is Some ==> s.waker->0.id() == k.waker
        &&& s.given@ ==> bit(w,4)
        &&& bit(w,4) && v.waiting && !v.taken ==> s.given@
        &&& v.waiting && s.waker is Some ==> (k.rings)(*s.waker->0.value())
        &&& bit(w,4) && s.stage is Some ==> has_output(*s.stage->0.value())
        &&& s.given@ && !v.taken && v.alive ==> v.waiting
    }
}

proof fn bits_small(w: u32) ensures w < 64 ==> w + 2 <= u32::MAX { }

// Hand over what an operation gives and takes, right after it changed the word from w.
proof fn settle<S, W>(tracked s: &mut Shared<S, W>, tracked p: &mut Purse<S, W>, k: Ids<W>, op: Op, w: u32)
    requires
        old(s).holds(k, w), old(s).word.id() == k.word, old(s).word.value() == changed(change_of(op), w), able(k, op, *old(p)),
    ensures final(s).word == old(s).word, final(s).holds(k, final(s).word.value()), after(k, op, *old(p), w, *final(p)),
{
    bits(w);
    if op is Pause || op is Finish {
        let tracked mut run = p.run.tracked_take();
        s.run.agree(&run);
        s.run.update(&mut run, false);
        s.free = Some(run);
    }
    if op is Pause { s.stage = Some(p.stage.tracked_take()); }
    if op is Finish {
        assert(s.ends@.dom().disjoint(Set::empty().insert(())));
        let tracked end = s.ends.insert((), ());
        s.ended = Some(end.persist());
        if bit(w, 32) { p.waker = Some(s.waker.tracked_take()); s.given@ = true; }
        if bit(w, 16) { s.stage = Some(p.stage.tracked_take()); }
    }
    if op is Join || op is Leave || op is Detach {
        let tracked mut view = p.view.tracked_take();
        s.view.agree(&view);
        let ghost v = view@;
        let ghost done = bit(w, 4);
        if op is Join {
            if !done { s.waker = Some(p.waker.tracked_take()); }
            s.view.update(&mut view, View { alive: true, waiting: true, taken: done, out: done });
        }
        if op is Leave {
            if !done { p.waker = Some(s.waker.tracked_take()); }
            s.view.update(&mut view, View { alive: true, waiting: false, taken: done, out: !done });
        }
        if op is Detach {
            if p.waker is None && !(done && v.waiting) { p.waker = Some(s.waker.tracked_take()); }
            s.view.update(&mut view, View { alive: false, waiting: false, taken: false, out: false });
        }
        if done { p.stage = Some(s.stage.tracked_take()); }
        p.view = Some(view);
    }
}

pub open spec fn sees<W>(k: Ids<W>, view: GhostVar<View>, waiting: bool, out: bool) -> bool {
    view.id() == k.view && view@ == (View { alive: true, waiting, taken: false, out })
}
pub open spec fn holding<S, W>(k: Ids<W>, p: Purse<S, W>) -> bool {
    &&& p.stage is Some ==> p.stage->0.id() == k.stage
    &&& p.waker is Some ==> p.waker->0.id() == k.waker
    &&& p.ended is Some ==> p.ended->0.id() == k.ended
}
// What each operation needs.
pub open spec fn able<S, W>(k: Ids<W>, op: Op, p: Purse<S, W>) -> bool {
    &&& holding(k, p)
    &&& match op {
        Op::Wake | Op::Abort => true,
        Op::Begin => false,
        Op::Pause | Op::Finish => p.stage is Some && p.run is Some && p.run->0.id() == k.run && p.run->0@ && p.waker is None
            && (op is Finish ==> has_output(*p.stage->0.value())),
        Op::Join => p.view is Some && sees(k, p.view->0, false, true) && p.waker is Some && (k.rings)(*p.waker->0.value()) && p.stage is None,
        Op::Leave => p.view is Some && sees(k, p.view->0, true, false) && p.waker is None && p.stage is None,
        Op::Detach => p.view is Some && sees(k, p.view->0, p.view->0@.waiting, p.waker is Some) && p.stage is None,
    }
}
// What each operation gives.
pub open spec fn after<S, W>(k: Ids<W>, op: Op, p: Purse<S, W>, word: u32, q: Purse<S, W>) -> bool {
    let done = bit(word, 4);
    &&& word < 64 && holding(k, q)
    &&& match op {
        Op::Wake | Op::Abort => q == p,
        Op::Begin => false,
        Op::Pause => q.stage is None,
        // Exactly who sees JOINING gets the waker, and has to call it.
        Op::Finish => {
            &&& q.waker is Some == bit(word, 32) && (q.waker is Some ==> (k.rings)(*q.waker->0.value()))
            &&& q.stage is Some == !bit(word, 16) && (q.stage is Some ==> has_output(*q.stage->0.value()))
        },
        // Who comes too late has both.
        Op::Join => if done { q.stage is Some && has_output(*q.stage->0.value()) && q.waker == p.waker } else { q.waker is None && q.view is Some && sees(k, q.view->0, true, false) },
        Op::Leave => if done { q.stage is Some && has_output(*q.stage->0.value()) } else { q.waker is Some && q.view is Some && sees(k, q.view->0, false, true) },
        Op::Detach => (done ==> q.stage is Some && has_output(*q.stage->0.value())) && (!(done && p.view->0@.waiting) ==> q.waker is Some),
    }
}

#[verifier::reject_recursive_types(W)]
pub struct Word<S, W> { pub bits: PAtomicU32, pub shared: Tracked<AtomicInvariant<Ids<W>, Shared<S, W>, Rules>> }
impl<S, W> Word<S, W> {
    pub open spec fn k(&self) -> Ids<W> { self.shared@.constant() }
    pub open spec fn guards(&self, waker: &Cell<W>, stage: &Cell<S>) -> bool {
        self.k().word == self.bits.id() && self.k().stage == stage.place.id() && self.k().waker == waker.place.id()
    }
    pub open spec fn within(&self, word: u32) -> bool { word < 64 }
    pub open spec fn runs(&self, own: &Owned<S>) -> bool {
        &&& self.owns_stage(own)
        &&& own.rest@.run is Some && own.rest@.run->0.id() == self.k().run && own.rest@.run->0@
    }
    pub open spec fn owns_stage(&self, own: &Owned<S>) -> bool { own.is_whole() && own.cell.place.id() == self.k().stage }
    pub open spec fn owns_waker(&self, own: &Owned<W>) -> bool { own.is_whole() && own.cell.place.id() == self.k().waker }
    pub open spec fn views(&self, view: GhostVar<View>, waiting: bool, out: bool) -> bool {
        sees(self.k(), view, waiting, out)
    }
    // The handle side between two calls. After `keep` it has the access to the waker.
    pub open spec fn belongs(&self, token: &Token<W>, waiting: bool) -> bool {
        &&& token.view@ is Some && self.views(token.view@->0, waiting, token.waker@ is Some)
        &&& token.waker@ is Some ==> token.waker@->0.id() == self.k().waker
        &&& waiting ==> token.waker@ is None
    }
    pub open spec fn reclaimed(&self, own: &Owned<W>, token: &Token<W>) -> bool {
        self.owns_waker(own) && token.view@ is Some && self.views(token.view@->0, false, true)
    }
    pub open spec fn at_hand(&self, p: Purse<S, W>) -> bool { holding(self.k(), p) }
}
}

#[verus_verify]
impl<S, W> Word<S, W> {
    #[verus_spec(out =>
        with Tracked(stage): Tracked<PointsTo<S>>, Tracked(waker): Tracked<PointsTo<W>>, Ghost(rings): Ghost<Rings<W>> -> view: Tracked<GhostVar<View>>
        ensures out.k().rings == rings, out.k().word == out.bits.id(), out.k().stage == stage.id(), out.k().waker == waker.id(), out.views(view@, false, false))]
    pub fn new() -> Self {
        let (bits, made) = PAtomicU32::new(START);
        proof_decl! {
            let tracked perm = made.get();
            let tracked (run_auth, free) = GhostVarAuth::new(false);
            let tracked (view_auth, view) = GhostVarAuth::new(View { alive: true, waiting: false, taken: false, out: false });
            let tracked (ends, _none) = GhostMapAuth::<(), ()>::new(Map::empty());
            let ghost ids = Ids { rings, word: bits.id(), stage: stage.id(), waker: waker.id(), run: run_auth.id(), view: view_auth.id(), ended: ends.id() };
            let tracked shared = Shared { word: perm, run: run_auth, view: view_auth, free: Some(free), stage: Some(stage), waker: Some(waker), given: Ghost(false), ends, ended: None };
            assert(17u32 < 64 && 17u32 & 1 != 0 && 17u32 & 2 == 0 && 17u32 & 4 == 0 && 17u32 & 16 != 0 && 17u32 & 32 == 0) by(bit_vector);
            assert(1u32 | 16u32 == 17u32) by(bit_vector);
            let tracked inv = AtomicInvariant::new(ids, shared, 0);
        }
        proof_with! {|= Tracked(view)}
        verus_exec_expr!(Word { bits, shared: Tracked(inv) })
    }

    // `take` says that the handle wants its waker, or the output if the task is done.
    #[verus_spec(old_word =>
        with Tracked(p): Tracked<&mut Purse<S, W>>, Ghost(take): Ghost<bool>
        requires self.can_load(*old(p), take),
        ensures self.loaded(*old(p), take, old_word, *final(p)))]
    pub fn load(&self) -> u32 { verus_exec_expr!(self.do_load(Tracked(p), Ghost(take))) }

    #[verus_spec(old_word =>
        with Tracked(p): Tracked<&mut Purse<S, W>>
        requires self.can_apply(op, *old(p)),
        ensures self.applied(op, *old(p), old_word, *final(p)))]
    pub fn apply(&self, op: Op) -> u32 { verus_exec_expr!(self.do_apply(op, Tracked(p))) }

    #[verus_spec(out =>
        with Tracked(p): Tracked<&mut Purse<S, W>>
        requires self.k().word == self.bits.id(), op is Begin, may_begin(seen), seen < 64, old(p).is_empty(),
        ensures match out {
            Ok(_) => self.at_hand(*final(p)) && final(p).stage is Some && final(p).run is Some && final(p).run->0.id() == self.k().run && final(p).run->0@,
            Err(now) => now < 64 && final(p).is_empty(),
        })]
    pub fn try_apply(&self, op: Op, seen: u32) -> Result<u32, u32> { verus_exec_expr!(self.do_try(op, seen, Tracked(p))) }
}

verus! {
impl<S, W> Word<S, W> {
    pub open spec fn can_load(&self, p: Purse<S, W>, take: bool) -> bool {
        &&& self.k().word == self.bits.id()
        &&& self.at_hand(p)
        &&& take ==> p.view is Some && p.stage is None && self.at_hand(p) && self.views(p.view->0, p.view->0@.waiting, p.waker is Some)
        &&& take && p.view->0@.waiting ==> p.waker is None
    }
    pub open spec fn loaded(&self, p: Purse<S, W>, take: bool, word: u32, q: Purse<S, W>) -> bool {
        &&& word < 64
        // Who knows that the task has ended sees it, and who sees it knows it from now on.
        &&& p.ended is Some ==> bit(word, 4)
        &&& self.at_hand(q) && (bit(word, 4) ==> q.ended is Some)
        &&& !take ==> q == (Purse { ended: q.ended, ..p })
        &&& take ==> q.view is Some
        &&& take && bit(word, 4) ==> q.stage is Some && has_output(*q.stage->0.value())
        // Only the end can have the waker then, and only if the handle waited.
        &&& take && bit(word, 4) && !p.view->0@.waiting ==> q.waker is Some
        &&& take && !bit(word, 4) && p.view->0@.waiting ==> q == (Purse { ended: q.ended, ..p })
        &&& take && !bit(word, 4) && !p.view->0@.waiting ==> q.waker is Some && self.views(q.view->0, false, true)
    }
    fn do_load(&self, Tracked(p): Tracked<&mut Purse<S, W>>, Ghost(take): Ghost<bool>) -> (word: u32)
        requires self.can_load(*old(p), take),
        ensures self.loaded(*old(p), take, word, *final(p)),
    {
        let word;
        open_atomic_invariant!(self.shared.borrow() => s => {
            word = self.bits.load(Tracked(&s.word));
            proof {
                bits(word);
                if p.ended is Some { p.ended.tracked_borrow().agree(&s.ends); }
                if bit(word, 4) { p.ended = Some(s.ended.tracked_borrow().duplicate()); }
                if take {
                    let tracked mut view = p.view.tracked_take();
                    s.view.agree(&view);
                    let ghost v = view@;
                    if bit(word, 4) {
                        p.stage = Some(s.stage.tracked_take());
                        if s.waker is Some { p.waker = Some(s.waker.tracked_take()); }
                        s.view.update(&mut view, View { taken: true, out: !v.waiting, ..v });
                    } else if !v.waiting {
                        if s.waker is Some { p.waker = Some(s.waker.tracked_take()); }
                        s.view.update(&mut view, View { out: true, ..v });
                    }
                    p.view = Some(view);
                }
            }
        });
        word
    }

    pub open spec fn can_apply(&self, op: Op, p: Purse<S, W>) -> bool { self.k().word == self.bits.id() && able(self.k(), op, p) }
    pub open spec fn applied(&self, op: Op, p: Purse<S, W>, word: u32, q: Purse<S, W>) -> bool { after(self.k(), op, p, word, q) }
    fn do_apply(&self, op: Op, Tracked(p): Tracked<&mut Purse<S, W>>) -> (word: u32)
        requires self.can_apply(op, *old(p)),
        ensures self.applied(op, *old(p), word, *final(p)),
    {
        // The one bridge to production, where these are the operations of AtomicU32.
        let word;
        match word_change(op) {
            Change::Set(bits) => open_atomic_invariant!(self.shared.borrow() => s => {
                let ghost w = s.word.value();
                word = self.bits.fetch_or(Tracked(&mut s.word), bits);
                proof { settle(&mut s, p, self.k(), op, w); }
            }),
            Change::Clear(bits) => open_atomic_invariant!(self.shared.borrow() => s => {
                let ghost w = s.word.value();
                word = self.bits.fetch_and(Tracked(&mut s.word), !bits);
                proof { settle(&mut s, p, self.k(), op, w); }
            }),
            Change::Add(bits) => open_atomic_invariant!(self.shared.borrow() => s => {
                let ghost w = s.word.value();
                proof { if op is Finish { s.run.agree(p.run.tracked_borrow()); } bits_small(w); }
                word = self.bits.fetch_add_wrapping(Tracked(&mut s.word), bits);
                proof { settle(&mut s, p, self.k(), op, w); }
            }),
        }
        word
    }

    fn do_try(&self, op: Op, seen: u32, Tracked(p): Tracked<&mut Purse<S, W>>) -> (out: Result<u32, u32>)
        requires self.k().word == self.bits.id(), op is Begin, may_begin(seen), seen < 64, old(p).is_empty(),
        ensures match out {
            Ok(_) => self.at_hand(*final(p)) && final(p).stage is Some && final(p).run is Some && final(p).run->0.id() == self.k().run && final(p).run->0@,
            Err(now) => now < 64 && final(p).is_empty(),
        },
    {
        let new = word_after(word_change(op), seen);
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            proof { bits(s.word.value()); }
            out = self.bits.compare_exchange_weak(Tracked(&mut s.word), seen, new);
            proof {
                if out is Ok {
                    let tracked mut run = s.free.tracked_take();
                    s.run.agree(&run);
                    s.run.update(&mut run, true);
                    p.run = Some(run);
                    p.stage = Some(s.stage.tracked_take());
                }
            }
        });
        out
    }
}
}
}
#[path = "../../ritsu/src/core/task/rights.rs"]
mod rights;

// Instantiate the generic cell policy used by wait and end, without an axiom about all W.
#[verus_verify]
#[verus_spec(out => ensures out.is_sound(), forall|w: Option<K>| #[trigger] out.rings(w) == (w is Some))]
fn handle_cells<S,K>(stage: S) -> rights::Cells<S, Option<K>> {
    proof_decl! { let ghost rings = |w: Option<K>| w is Some; }
    proof_with! { Ghost(rings) }
    let (cells, _) = rights::Cells::new(stage, None);
    cells
}
fn main() {}

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}
