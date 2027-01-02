// The protocol of one task, for any number of threads that wake, abort, poll and
// join it in any interleaving of their atomic operations.
//
// Proved, with the operations and decisions of src/state.rs:
// - at most one execution right exists. It is a linear value that owns the memory
//   of the future, so polls and destruction exclude each other (invariant 1)
// - an accepted wake or abort leaves QUEUED set until the next Begin or the end,
//   and while QUEUED is set the right exists outside the word. So whoever holds it
//   cannot give it up without queueing it again (invariant 2, safety part).
//   proofs/token.rs carries this same Right through the worker queues.
// - DONE is final. The future is destroyed once, the output is stored once, and
//   exactly one of handle and finisher receives it (invariant 3)
// - the waker cell has one owner at a time
//
// The bodies of run, cancel, join and detach mirror src/task.rs step by step. They
// are not the same text.
//
// Assumed: sequential consistency. Production uses SeqCst for every operation on the
// word, so the proof covers the orderings that run. Also assumed: a
// Runnable is run or cancelled in the end, because Verus lets a linear value be
// forgotten. Drop of Runnable and the queues are responsible for that.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
use vstd::atomic::*;
use vstd::cell::pcell::{PCell, PointsTo};
use vstd::cell::CellId;
use vstd::invariant::*;
use vstd::resource::ghost_var::*;
use vstd::resource::Loc;

#[path = "../../ritsu/src/core/state.rs"]
pub(crate) mod state;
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
        w & 7 == 1 ==> ({let n = (w + 1) as u32; n < 64 && !bit(n,1) && bit(n,2) && !bit(n,4) && bit(n,8)==bit(w,8) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        ({let n = w & !2; n < 64 && bit(n,1)==bit(w,1) && !bit(n,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        bit(w,2) && !bit(w,4) ==> ({let n = (w + 2) as u32; n < 64 && bit(n,1)==bit(w,1) && !bit(n,2) && bit(n,4) && bit(n,8)==bit(w,8) && bit(n,16)==bit(w,16) && bit(n,32)==bit(w,32)}),
        ({let n = w | 32; n < 64 && bit(n,1)==bit(w,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && bit(n,32)}),
        ({let n = w & !32; n < 64 && bit(n,1)==bit(w,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && bit(n,16)==bit(w,16) && !bit(n,32)}),
        ({let n = w & !48; n < 64 && bit(n,1)==bit(w,1) && bit(n,2)==bit(w,2) && bit(n,4)==bit(w,4) && !bit(n,16) && !bit(n,32)}),
        (w & 7 == 0) == (!bit(w,1) && !bit(w,2) && !bit(w,4)),
        (w & 7 == 1) == (bit(w,1) && !bit(w,2) && !bit(w,4)),
{
    assert(w < 64 ==> ({let n = w | 1; n < 64 && n&1!=0 && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 ==> ({let n = w | 9; n < 64 && n&1!=0 && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 && w & 7 == 1 ==> ({let n = add(w, 1); n < 64 && n&1==0 && n&2!=0 && n&4==0 && n&8==w&8 && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 ==> ({let n = w & !2; n < 64 && (n&1!=0)==(w&1!=0) && n&2==0 && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 && w&2!=0 && w&4==0 ==> ({let n = add(w, 2); n < 64 && (n&1!=0)==(w&1!=0) && n&2==0 && n&4!=0 && n&8==w&8 && (n&16!=0)==(w&16!=0) && (n&32!=0)==(w&32!=0)})) by(bit_vector);
    assert(w < 64 ==> ({let n = w | 32; n < 64 && (n&1!=0)==(w&1!=0) && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && n&32!=0})) by(bit_vector);
    assert(w < 64 ==> ({let n = w & !32; n < 64 && (n&1!=0)==(w&1!=0) && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && (n&16!=0)==(w&16!=0) && n&32==0})) by(bit_vector);
    assert(w < 64 ==> ({let n = w & !48; n < 64 && (n&1!=0)==(w&1!=0) && (n&2!=0)==(w&2!=0) && (n&4!=0)==(w&4!=0) && n&16==0 && n&32==0})) by(bit_vector);
    assert((w & 7 == 0) == (w&1==0 && w&2==0 && w&4==0)) by(bit_vector);
    assert((w & 7 == 1) == (w&1!=0 && w&2==0 && w&4==0)) by(bit_vector);
}

pub enum Stage<F, T> { Future(F), Output(T), Empty }

// Where the execution right is. Queued and Running mean that a thread or a queue
// holds it.
pub enum Phase { Idle, Queued, Running, Done }

// What the handle knows. Nobody else changes it.
pub ghost struct View { pub alive: bool, pub waiting: bool, pub taken: bool }

pub ghost struct Ids { word: AtomicCellId, stage: CellId, waker: CellId, phase: Loc, handle: Loc }

// The execution right. It owns the memory of the future.
pub tracked struct Right<F, T> {
    stage: PointsTo<Stage<F, T>>,
    phase: GhostVar<Phase>,
}
// The rights of the handle. It owns the waker cell while it is not waiting.
pub tracked struct Owner<W> {
    view: GhostVar<View>,
    waker: Option<PointsTo<Option<W>>>,
}

pub tracked struct Shared<F, T, W> {
    word: PermissionU32,
    phase: GhostVarAuth<Phase>,
    handle: GhostVarAuth<View>,
    // Parked here while nobody has them.
    right: Option<Right<F, T>>,
    output: Option<PointsTo<Stage<F, T>>>,
    waker: Option<PointsTo<Option<W>>>,
    // A wake or abort was accepted and no Begin has followed.
    woken: Ghost<bool>,
    // How often each happened. Never more than once.
    destroyed: Ghost<nat>,
}

pub struct Protocol;
impl<F, T, W> InvariantPredicate<Ids, Shared<F, T, W>> for Protocol {
    closed spec fn inv(k: Ids, s: Shared<F, T, W>) -> bool {
        let w = s.word.value();
        let done = s.phase@ == Phase::Done;
        &&& s.word.id() == k.word && s.phase.id() == k.phase && s.handle.id() == k.handle
        &&& w < 64
        &&& match s.phase@ {
            Phase::Idle => !bit(w,1) && !bit(w,2) && !bit(w,4),
            Phase::Queued => bit(w,1) && !bit(w,2) && !bit(w,4),
            Phase::Running => bit(w,2) && !bit(w,4),
            Phase::Done => !bit(w,2) && bit(w,4),
        }
        &&& s.handle@.alive == bit(w,16)
        &&& s.handle@.waiting == bit(w,32)
        &&& s.right.is_some() == (s.phase@ == Phase::Idle)
        &&& s.right.is_some() ==> s.right.unwrap().wf(k, Phase::Idle)
        &&& s.output.is_some() == (done && s.handle@.alive && !s.handle@.taken)
        &&& s.output.is_some() ==> s.output.unwrap().id() == k.stage && s.output.unwrap().value() is Output
        &&& s.handle@.taken ==> done
        &&& s.waker.is_some() == (s.handle@.waiting && !done)
        &&& s.waker.is_some() ==> s.waker.unwrap().id() == k.waker
        &&& s.woken@ ==> done || bit(w,1)
        &&& s.destroyed@ == (if done { 1nat } else { 0nat })
    }
}

impl<F, T> Right<F, T> {
    pub closed spec fn wf(self, k: Ids, phase: Phase) -> bool {
        &&& self.stage.id() == k.stage && self.phase.id() == k.phase && self.phase@ == phase
        &&& self.stage.value() is Future
    }
}
impl<W> Owner<W> {
    pub closed spec fn wf(self, k: Ids) -> bool {
        &&& self.view.id() == k.handle && self.view@.alive
        &&& self.waker.is_some() == !self.view@.waiting
        &&& self.waker.is_some() ==> self.waker.unwrap().id() == k.waker
    }
    pub closed spec fn waits(self) -> bool { self.view@.waiting }
    pub closed spec fn taken(self) -> bool { self.view@.taken }
}

pub struct Task<F, T, W> {
    word: PAtomicU32,
    stage: PCell<Stage<F, T>>,
    waker: PCell<Option<W>>,
    shared: Tracked<AtomicInvariant<Ids, Shared<F, T, W>, Protocol>>,
}

// Between destruction and publishing DONE the roll can already release this task.
pub tracked struct Retired<F,T> {
    stage: PointsTo<Stage<F,T>>,
    phase: GhostVar<Phase>,
}
impl<F,T> Retired<F,T> {
    pub closed spec fn wf(self, k:Ids) -> bool {
        self.stage.id() == k.stage && self.stage.value() is Output
            && self.phase.id() == k.phase && self.phase@ == Phase::Running
    }
}

// The one bridge to production: `apply` in src/task/word.rs maps a Change to the same
// three operations. The operations below take the one that `word_change` returns.
impl<F, T, W> Task<F, T, W> {
    pub closed spec fn k(&self) -> Ids { self.shared@.constant() }
    pub closed spec fn wf(&self) -> bool {
        self.k().word == self.word.id() && self.k().stage == self.stage.id() && self.k().waker == self.waker.id()
    }

    pub fn new(future: F) -> (out: (Self, Tracked<Right<F, T>>, Tracked<Owner<W>>))
        ensures out.0.wf(), out.1@.wf(out.0.k(), Phase::Queued), out.2@.wf(out.0.k()), !out.2@.waits(), !out.2@.taken(),
    {
        let (word, Tracked(perm)) = PAtomicU32::new(START);
        let (stage, Tracked(stage_perm)) = PCell::new(Stage::Future(future));
        let (waker, Tracked(waker_perm)) = PCell::new(None);
        let tracked (phase_auth, phase) = GhostVarAuth::new(Phase::Queued);
        let tracked (handle_auth, view) = GhostVarAuth::new(View { alive: true, waiting: false, taken: false });
        let ghost ids = Ids { word: word.id(), stage: stage.id(), waker: waker.id(), phase: phase_auth.id(), handle: handle_auth.id() };
        let tracked shared = Shared { word: perm, phase: phase_auth, handle: handle_auth, right: None, output: None, waker: None,
            woken: Ghost(true), destroyed: Ghost(0) };
        proof {
            assert(17u32 < 64 && 17u32 & 1 != 0 && 17u32 & 2 == 0 && 17u32 & 4 == 0 && 17u32 & 16 != 0 && 17u32 & 32 == 0) by(bit_vector);
            assert(1u32 | 16u32 == 17u32) by(bit_vector);
        }
        let tracked inv = AtomicInvariant::new(ids, shared, 0);
        let task = Task { word, stage, waker, shared: Tracked(inv) };
        (task, Tracked(Right { stage: stage_perm, phase }), Tracked(Owner { view, waker: Some(waker_perm) }))
    }

    // Any thread, at any time, any number of times.
    pub fn wake(&self, abort: bool) -> (out: (bool, Tracked<Option<Right<F, T>>>, Ghost<Phase>))
        requires self.wf(),
        ensures out.0 == out.1@.is_some(), out.0 ==> out.1@.unwrap().wf(self.k(), Phase::Queued),
            out.0 == (out.2@ is Idle),
    {
        let old;
        let ghost mut before = Phase::Idle;
        let tracked mut right: Option<Right<F, T>> = None;
        let op = if abort { Op::Abort } else { Op::Wake };
        let change = word_change(op);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); }
            let bits = match change { Change::Set(bits) => bits, _ => 0 };
            old = self.word.fetch_or(Tracked(&mut s.word), bits);
            proof {
                before = s.phase@;
                s.woken@ = true;
                if gains_right(old) {
                    let tracked mut r = s.right.tracked_take();
                    s.phase.agree(&r.phase);
                    s.phase.update(&mut r.phase, Phase::Queued);
                    right = Some(r);
                }
            }
        });
        (must_queue(old), Tracked(right), Ghost(before))
    }

    // The holder of a queued right.
    pub fn begin(&self, Tracked(right): Tracked<&mut Right<F, T>>) -> (old: u32)
        requires self.wf(), old(right).wf(self.k(), Phase::Queued),
        ensures final(right).wf(self.k(), Phase::Running), may_begin(old),
    {
        let old;
        let change = word_change(Op::Begin);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.phase.agree(&right.phase); }
            let bits = match change { Change::Add(bits) => bits, _ => 0 };
            old = self.word.fetch_add_wrapping(Tracked(&mut s.word), bits);
            proof {
                s.woken@ = false;
                s.phase.update(&mut right.phase, Phase::Running);
            }
        });
        old
    }

    pub fn pause(&self, Tracked(right): Tracked<Right<F, T>>) -> (out: (bool, Tracked<Option<Right<F, T>>>))
        requires self.wf(), right.wf(self.k(), Phase::Running),
        ensures out.0 == out.1@.is_some(), out.0 ==> out.1@.unwrap().wf(self.k(), Phase::Queued),
    {
        let old;
        let tracked mut right = right;
        let tracked mut kept: Option<Right<F, T>> = None;
        let change = word_change(Op::Pause);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.phase.agree(&right.phase); }
            let bits = match change { Change::Clear(bits) => bits, _ => 0 };
            old = self.word.fetch_and(Tracked(&mut s.word), !bits);
            proof {
                if bit(old, 1) {
                    s.phase.update(&mut right.phase, Phase::Queued);
                    kept = Some(right);
                } else {
                    // Nothing was accepted since Begin, so no wake is lost.
                    assert(!s.woken@);
                    s.phase.update(&mut right.phase, Phase::Idle);
                    s.right = Some(right);
                }
            }
        });
        (must_requeue(old), Tracked(kept))
    }

    pub fn destroy(&self, output: T, Tracked(right): Tracked<Right<F, T>>) -> (out: Tracked<Retired<F,T>>)
        requires self.wf(), right.wf(self.k(), Phase::Running),
        ensures out@.wf(self.k()),
    {
        let tracked mut right = right;
        let future = self.stage.replace(Tracked(&mut right.stage), Stage::Empty);
        assert(future is Future);
        let none = self.stage.replace(Tracked(&mut right.stage), Stage::Output(output));
        assert(none is Empty);
        let tracked Right { stage, phase } = right;
        Tracked(Retired { stage, phase })
    }

    pub fn publish(&self, Tracked(retired): Tracked<Retired<F,T>>) -> (out: (Option<W>, Option<T>))
        requires self.wf(), retired.wf(self.k()),
    {
        let tracked Retired { stage, mut phase } = retired;
        let tracked mut stage: Option<PointsTo<Stage<F, T>>> = Some(stage);
        let tracked mut waker: Option<PointsTo<Option<W>>> = None;
        let old;
        let change = word_change(Op::Finish);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.phase.agree(&phase); }
            let bits = match change { Change::Add(bits) => bits, _ => 0 };
            old = self.word.fetch_add_wrapping(Tracked(&mut s.word), bits);
            proof {
                s.phase.update(&mut phase, Phase::Done);
                s.destroyed@ = s.destroyed@ + 1;
                if bit(old, 32) { waker = Some(s.waker.tracked_take()); }
                if bit(old, 16) { s.output = Some(stage.tracked_take()); }
            }
        });
        let notify = if must_notify(old) {
            let tracked mut waker = waker.tracked_unwrap();
            self.waker.replace(Tracked(&mut waker), None)
        } else { None };
        let unwanted = if must_discard(old) {
            let tracked mut stage = stage.tracked_unwrap();
            match self.stage.replace(Tracked(&mut stage), Stage::Empty) {
                Stage::Output(output) => Some(output),
                _ => { assert(false); None },
            }
        } else { None };
        (notify, unwanted)
    }

    fn finish(&self, output:T, right:Tracked<Right<F,T>>) -> (Option<W>,Option<T>)
        requires self.wf(), right@.wf(self.k(),Phase::Running),
    {
        self.publish(self.destroy(output,right))
    }

    // One turn of the holder. `poll` stands for the code of a user, which gets the
    // future while the right is held. Some is the right to queue again.
    pub fn run(&self, Tracked(right): Tracked<Right<F, T>>, poll: Option<T>, cancelled: T) -> (out: (bool, Tracked<Option<Right<F, T>>>))
        requires self.wf(), right.wf(self.k(), Phase::Queued),
        ensures out.0 == out.1@.is_some(), out.0 ==> out.1@.unwrap().wf(self.k(), Phase::Queued),
    {
        let tracked mut right = right;
        let old = self.begin(Tracked(&mut right));
        assert(can_begin.requires((old,)));
        if must_cancel(old) {
            self.finish(cancelled, Tracked(right));
            return (false, Tracked(None));
        }
        match self.stage.borrow(Tracked(&right.stage)) {
            Stage::Future(_) => {},
            _ => { assert(false); },
        }
        match poll {
            None => self.pause(Tracked(right)),
            Some(output) => { self.finish(output, Tracked(right)); (false, Tracked(None)) },
        }
    }

    pub closed spec fn is_output(&self, stage: PointsTo<Stage<F, T>>) -> bool {
        stage.id() == self.k().stage && stage.value() is Output
    }

    // The three ways in which the handle can see DONE. Each hands it the output.
    // Join: put the waker to use. If DONE is set, the waker stays ours, and production
    // leaves it to the drop of the task.
    fn arm(&self, Tracked(owner): Tracked<&mut Owner<W>>) -> (out: (bool, Tracked<Option<PointsTo<Stage<F, T>>>>))
        requires self.wf(), old(owner).wf(self.k()), !old(owner).waits(), !old(owner).taken(),
        ensures out.0 == out.1@.is_some(), out.0 ==> self.is_output(out.1@.unwrap()),
            !out.0 ==> final(owner).wf(self.k()) && !final(owner).taken() && final(owner).waits(),
    {
        let old;
        let tracked mut stage: Option<PointsTo<Stage<F, T>>> = None;
        let change = word_change(Op::Join);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.handle.agree(&owner.view); }
            let bits = match change { Change::Set(bits) => bits, _ => 0 };
            old = self.word.fetch_or(Tracked(&mut s.word), bits);
            proof {
                let done = bit(old, 4);
                let ghost next = View { waiting: true, taken: done, ..owner.view@ };
                s.handle.update(&mut owner.view, next);
                if done { stage = Some(s.output.tracked_take()); }
                else { s.waker = Some(owner.waker.tracked_take()); }
            }
        });
        (is_done(old), Tracked(stage))
    }

    // Leave: take the waker back.
    fn leave(&self, Tracked(owner): Tracked<&mut Owner<W>>) -> (out: (bool, Tracked<Option<PointsTo<Stage<F, T>>>>))
        requires self.wf(), old(owner).wf(self.k()), old(owner).waits(), !old(owner).taken(),
        ensures out.0 == out.1@.is_some(), out.0 ==> self.is_output(out.1@.unwrap()),
            !out.0 ==> final(owner).wf(self.k()) && !final(owner).taken() && !final(owner).waits(),
    {
        let old;
        let tracked mut stage: Option<PointsTo<Stage<F, T>>> = None;
        let change = word_change(Op::Leave);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.handle.agree(&owner.view); }
            let bits = match change { Change::Clear(bits) => bits, _ => 0 };
            old = self.word.fetch_and(Tracked(&mut s.word), !bits);
            proof {
                let done = bit(old, 4);
                let ghost next = View { waiting: false, taken: done, ..owner.view@ };
                s.handle.update(&mut owner.view, next);
                if done { stage = Some(s.output.tracked_take()); }
                else { owner.waker = Some(s.waker.tracked_take()); }
            }
        });
        (is_done(old), Tracked(stage))
    }

    // The load in is_finished.
    fn peek(&self, Tracked(owner): Tracked<&mut Owner<W>>) -> (out: (bool, Tracked<Option<PointsTo<Stage<F, T>>>>))
        requires self.wf(), old(owner).wf(self.k()), !old(owner).taken(),
        ensures out.0 == out.1@.is_some(), out.0 ==> self.is_output(out.1@.unwrap()),
            !out.0 ==> final(owner).wf(self.k()) && !final(owner).taken() && final(owner).waits() == old(owner).waits(),
    {
        let old;
        let tracked mut stage: Option<PointsTo<Stage<F, T>>> = None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.handle.agree(&owner.view); }
            old = self.word.load(Tracked(&s.word));
            proof {
                if bit(old, 4) {
                    let ghost next = View { taken: true, ..owner.view@ };
                    s.handle.update(&mut owner.view, next);
                    stage = Some(s.output.tracked_take());
                }
            }
        });
        (is_done(old), Tracked(stage))
    }

    fn collect(&self, Tracked(stage): Tracked<Option<PointsTo<Stage<F, T>>>>) -> (output: Option<T>)
        requires self.wf(), stage.is_some(), self.is_output(stage.unwrap()),
        ensures output.is_some(),
    {
        let tracked mut stage = stage.tracked_unwrap();
        match self.stage.replace(Tracked(&mut stage), Stage::Empty) {
            Stage::Output(output) => Some(output),
            _ => { assert(false); None },
        }
    }

    // Either the output, once, or the handle waits with its waker in place.
    pub fn join(&self, waker: W, Tracked(owner): Tracked<Owner<W>>, waiting: bool) -> (out: (Option<T>, Tracked<Option<Owner<W>>>))
        requires self.wf(), owner.wf(self.k()), owner.waits() == waiting, !owner.taken(),
        ensures out.0.is_some() == out.1@.is_none(),
            out.1@.is_some() ==> out.1@.unwrap().wf(self.k()) && out.1@.unwrap().waits() && !out.1@.unwrap().taken(),
    {
        let tracked mut owner = owner;
        let (done, stage) = self.peek(Tracked(&mut owner));
        if done { return (self.collect(stage), Tracked(None)); }
        if waiting {
            let (done, stage) = self.leave(Tracked(&mut owner));
            if done { return (self.collect(stage), Tracked(None)); }
        }
        let tracked mut cell = owner.waker.tracked_take();
        let _old = self.waker.replace(Tracked(&mut cell), Some(waker));
        proof { owner.waker = Some(cell); }
        let (done, stage) = self.arm(Tracked(&mut owner));
        if done { return (self.collect(stage), Tracked(None)); }
        (None, Tracked(Some(owner)))
    }

    // Returns the waker and the output that the handle has to drop.
    pub fn detach(&self, Tracked(owner): Tracked<Owner<W>>, waiting: bool) -> (out: (Option<T>, Option<W>))
        requires self.wf(), owner.wf(self.k()), owner.waits() == waiting, !owner.taken(),
    {
        let tracked mut owner = owner;
        let tracked mut stage: Option<PointsTo<Stage<F, T>>> = None;
        let old;
        let change = word_change(Op::Detach);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost w = s.word.value();
            proof { bits(w); s.handle.agree(&owner.view); }
            let bits = match change { Change::Clear(bits) => bits, _ => 0 };
            old = self.word.fetch_and(Tracked(&mut s.word), !bits);
            proof {
                if bit(old, 4) { stage = Some(s.output.tracked_take()); }
                else if owner.view@.waiting { owner.waker = Some(s.waker.tracked_take()); }
                s.handle.update(&mut owner.view, View { alive: false, waiting: false, taken: false });
            }
        });
        let done = is_done(old);
        let output = if done {
            self.collect(Tracked(stage))
        } else { None };
        let waker = if !(done && waiting) {
            let tracked mut cell = owner.waker.tracked_take();
            self.waker.replace(Tracked(&mut cell), None)
        } else { None };
        (output, waker)
    }
}

fn main() {}
}
