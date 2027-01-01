//! Who may touch the cells of a task. No unsafe code is here, but the
//! unsafe code relies on it: each function that makes an [`Owned`] promises that nobody else
//! has one for that cell. `proofs/task_rights.rs` proves this text as it is.
//!
//! # Contract
//!
//! [`Owned`] is the exclusive access to one cell. It can be neither cloned nor copied, and
//! the cell is reached through nothing else. **So the cells are safe if no two of them
//! exist for one cell at the same time.** They are made in the functions below, each
//! right after the operation on the word that gives the cell to the caller:
//!
//! | Function | Operation | Cell |
//! | --- | --- | --- |
//! | [`Cells::begin`] | QUEUED becomes RUNNING. Refused in every other state | stage |
//! | [`Running::finish`] | RUNNING becomes DONE | stage if HANDLE was clear, waker if JOINING was set |
//! | [`Cells::reclaim`] | The handle sees DONE, or clears JOINING before it | stage after DONE, waker unless it was given to the end |
//! | [`Reclaimed::arm`] | The handle sets JOINING and finds DONE | stage and waker |
//! | [`Cells::detach`] | The handle clears HANDLE and JOINING | stage after DONE, waker unless it was given to the end |
//!
//! **A right ends before the operation that gives its cell away becomes visible.** `pause`,
//! `finish` and `arm` take the right by value and drop the access before they touch the
//! word. A caller can neither keep the access, because its field is private and nothing
//! leaves the closure of `with`, nor exchange it with that of another task.
//! **No waker stays behind.** After the end the cell of the waker is handed out once more, to the
//! end or to the handle, and whoever gets it empties it. So the memory of a task holds no value of a
//! user when the last reference to it goes, which can be in the hand of a worker.
//!
//! `tests/rights.rs` shows that these programs do not compile. The proof covers any
//! number of threads: these operations never give one cell to two owners. The one [`Side`] of a task is made
//! together with its allocation, and only it can act for the handle.
//!
//! A [`Side`] on the wrong task can only come from a fault of this crate, since users never
//! see one. It ends the process.
use super::{
    broken,
    cell::{address, Cell, Owned, Token},
    word::Word,
};
#[cfg(verus_only)]
use super::{
    cell::{did, Rest, Rights},
    *,
};
use crate::moving_core::state::{self, Op};
#[cfg(verus_only)]
use vstd::prelude::*;

// What the contracts below say about the private fields.
#[cfg(verus_only)]
verus! {
impl<S, W> Cells<S, W> {
    // The word decides about just these two cells.
    pub closed spec fn is_sound(&self) -> bool { self.word.guards(&self.waker, &self.stage) }
    pub closed spec fn owns_stage(&self, own: &Owned<S>) -> bool { self.word.owns_stage(own) }
    pub closed spec fn owns_waker(&self, own: &Owned<W>) -> bool { self.word.owns_waker(own) }
    pub closed spec fn knows(&self, ended: Ended) -> bool { ended.id() == self.word.k().ended }
    pub closed spec fn rings(&self, w: W) -> bool { (self.word.k().rings)(w) }
    pub closed spec fn fits(&self, token: &Token<W>) -> bool { self.word.belongs(token, false) }
}
impl<W> Side<W> {
    pub closed spec fn is_of<S>(&self, cells: &Cells<S, W>) -> bool { cells.word.belongs(&self.token, self.waiting) }
    pub closed spec fn is_waiting(&self) -> bool { self.waiting }
}
impl<'a, S, W> Running<'a, S, W> {
    pub closed spec fn cells(&self) -> &Cells<S, W> { self.cells }
    pub closed spec fn is_sound(&self) -> bool { self.cells.is_sound() && self.cells.word.runs(&self.stage) }
    pub closed spec fn value(&self) -> S { self.stage.value() }
}
impl<'a, S, W> Reclaimed<'a, S, W> {
    pub closed spec fn cells(&self) -> &Cells<S, W> { self.cells }
    pub closed spec fn is_sound(&self) -> bool {
        self.cells.is_sound() && self.cells.word.reclaimed(&self.waker, &self.side.token) && !self.side.waiting
    }
    pub closed spec fn value(&self) -> W { self.waker.value() }
}
impl<'a, S, W> Missed<'a, S, W> {
    pub closed spec fn is_whole(&self) -> bool { self.waker is Some ==> self.waker->0.is_whole() }
    pub(super) open(super) spec fn is_from(&self, cells: &Cells<S, W>) -> bool {
        &&& self.waker is Some ==> cells.owns_waker(&self.waker->0)
        &&& self.is_whole()
        &&& cells.owns_stage(&self.stage) && has_output(self.stage.value())
    }
}
impl<'a, S, W> Finished<'a, S, W> {
    pub(super) open(super) spec fn is_from(&self, cells: &Cells<S, W>) -> bool {
        &&& self.waker is Some ==> cells.owns_waker(&self.waker->0)
        &&& self.stage is Some ==> cells.owns_stage(&self.stage->0) && has_output(self.stage->0.value())
    }
}
}

/// The shared part of a task. `S` is its stage and `W` the waker of its handle.
#[cfg_attr(verus_only, verus_verify, verifier::reject_recursive_types(W))]
pub(super) struct Cells<S, W> {
    word: Word<S, W>,
    waker: Cell<W>,
    stage: Cell<S>,
}

/// The handle side of one task. Made once, in [`place`].
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Side<W> {
    /// The address of its cells. They cannot move or be freed while the handle keeps the
    /// task alive.
    cells: usize,
    /// JOINING was set and not taken back.
    waiting: bool,
    token: Token<W>,
}

/// The execution right while the task runs.
#[cfg_attr(verus_only, verus_verify, verifier::reject_recursive_types(W))]
pub(super) struct Running<'a, S, W> {
    cells: &'a Cells<S, W>,
    /// Private, or the stages of two running tasks could be swapped. Pausing one would then
    /// leave a right to its future in the other.
    stage: Owned<'a, S>,
}

/// The future of a task is gone, and nobody polls it again. Made only at the end of a task, once, and
/// it can be neither cloned nor copied. A list that asks for one cannot lose a task that still runs.
#[cfg_attr(verus_only, verus_verify)]
pub struct Retired(());

/// What the end of a task leaves to the one who ended it.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Finished<'a, S, W> {
    /// The waker to call.
    pub(super) waker: Option<Owned<'a, W>>,
    /// The output that nobody wants.
    pub(super) stage: Option<Owned<'a, S>>,
}

/// What the handle gets if the task has ended.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Missed<'a, S, W> {
    /// The output.
    pub(super) stage: Owned<'a, S>,
    /// Its waker, unless the end has that. Nobody will call it.
    pub(super) waker: Option<Owned<'a, W>>,
}

/// The handle has its waker back.
#[cfg_attr(verus_only, verus_verify, verifier::reject_recursive_types(W))]
pub(super) struct Reclaimed<'a, S, W> {
    cells: &'a Cells<S, W>,
    /// Private for the same reason.
    waker: Owned<'a, W>,
    side: Side<W>,
}

#[cfg_attr(verus_only, verus_verify)]
impl<S, W> Cells<S, W> {
    /// A queued task, and the token of its one handle.
    #[cfg_attr(verus_only, verus_spec(out =>
        with Ghost(rings): Ghost<Rings<W>>
        ensures out.0.is_sound(), out.0.fits(&out.1), forall|w: W| #[trigger] out.0.rings(w) == rings(w),
    ))]
    pub(super) fn new(stage: S, waker: W) -> (Self, Token<W>) {
        #[cfg(verus_only)]
        proof_decl! {
            let tracked stage_access: PointsTo<S>;
            let tracked waker_access: PointsTo<W>;
            let tracked rights: GhostVar<View>;
        }
        #[cfg(verus_only)]
        proof_with! { => Tracked(stage_access) }
        let stage = Cell::new(stage);
        #[cfg(verus_only)]
        proof_with! { => Tracked(waker_access) }
        let waker = Cell::new(waker);
        #[cfg(verus_only)]
        proof_with! { Tracked(stage_access), Tracked(waker_access), Ghost(rings) => Tracked(rights) }
        let word = Word::new();
        #[cfg(verus_only)]
        proof_with! { Tracked(rights) }
        let token = Token::new();
        (Self { word, waker, stage }, token)
    }

    /// The handle side of this task, once its cells are where they stay.
    #[cfg_attr(verus_only, verus_spec(out => requires self.fits(&token), ensures out.is_of(self)))]
    pub(super) fn side(&self, token: Token<W>) -> Side<W> {
        Side {
            cells: address(self),
            waiting: false,
            token,
        }
    }

    /// A side of another task can only come from a fault of this crate.
    #[cfg_attr(verus_only, verus_spec())]
    fn check(&self, side: &Side<W>) {
        if side.cells != address(self) {
            broken();
        }
    }

    /// Whether the caller now has the duty to queue the task.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    #[inline(always)]
    pub(super) fn wake(&self) -> bool {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse) }
        let old = self.word.apply(Op::Wake);
        state::must_queue(old)
    }

    /// The same, and the next run destroys the future.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    #[inline(always)]
    pub(super) fn abort(&self) -> bool {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse) }
        let old = self.word.apply(Op::Abort);
        state::must_queue(old)
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        with -> ended: Tracked<Option<Ended>>
        requires self.is_sound(),
        ensures out ==> ended@ is Some && self.knows(ended@->0),
    ))]
    pub(super) fn is_done(&self) -> bool {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse), Ghost(false) }
        let old = self.word.load();
        let done = state::is_done(old);
        #[cfg(verus_only)]
        proof_decl! { let tracked ended = purse.ended; }
        #[cfg(verus_only)]
        proof_with! { |= Tracked(ended) }
        done
    }

    /// Start to run a queued task. True asks to destroy the future. In every other state
    /// somebody else owns the future or it is gone, and the process ends.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out => requires self.is_sound(), ensures out.0.is_sound(), out.0.cells() == self))]
    #[inline(always)]
    pub(super) fn begin(&self) -> (Running<'_, S, W>, bool) {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse), Ghost(false) }
        let mut old = self.word.load();
        #[cfg(verus_only)]
        proof! { purse.ended = None; }
        // Wakes, aborts and the handle change other bits, so then this tries again. Only the
        // caller can change these. A plain addition would show the output to others in a
        // wrong state, before the mistake is noticed.
        #[cfg_attr(verus_only, verus_spec(invariant
            self.is_sound(), purse.is_empty(), self.word.within(old),
        ))]
        while state::can_begin(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(&mut purse) }
            let tried = self.word.try_apply(Op::Begin, old);
            match tried {
                Ok(_) => {
                    #[cfg(verus_only)]
                    proof_with! { Tracked(purse.stage.tracked_take()), Tracked(purse.run) }
                    let stage = Owned::new(&self.stage);
                    let running = Running { cells: self, stage };
                    return (running, state::must_cancel(old));
                }
                Err(now) => old = now,
            }
        }
        broken()
    }

    /// Take the waker back, or the output if the task is done. The output goes out once,
    /// because the side is used up.
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(ended): Tracked<Option<Ended>>
        requires self.is_sound(), side.is_of(self), ended is Some ==> self.knows(ended->0),
        ensures ended is Some ==> out is Err, match out {
            Ok(own) => own.is_sound() && own.cells() == self,
            Err(missed) => missed.is_from(self) && (missed.waker is None ==> side.is_waiting()),
        }
    ))]
    #[inline(always)]
    pub(super) fn reclaim(&self, side: Side<W>) -> Result<Reclaimed<'_, S, W>, Missed<'_, S, W>> {
        self.check(&side);
        let Side {
            cells,
            waiting,
            token,
        } = side;
        #[cfg(verus_only)]
        proof_decl! { let tracked rights: Rights<W>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(rights) }
        let token = token.open();
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse { stage: None, run: None, waker: rights.waker, view: rights.view, ended: ended }; }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse), Ghost(true) }
        let mut old = self.word.load();
        if waiting && !state::is_done(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(&mut purse) }
            let left = self.word.apply(Op::Leave);
            old = left;
        }
        if state::is_done(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }
            let stage = Owned::new(&self.stage);
            let mut waker = None;
            if !waiting {
                #[cfg(verus_only)]
                proof_with! { Tracked(purse.waker.tracked_take()), Tracked(None) }
                let own = Owned::new(&self.waker);
                waker = Some(own);
            }
            return Err(Missed { stage, waker });
        }
        #[cfg(verus_only)]
        proof_with! { Tracked(purse.waker.tracked_take()), Tracked(None) }
        let waker = Owned::new(&self.waker);
        #[cfg(verus_only)]
        proof_with! { Tracked(None), Tracked(purse.view.tracked_take()) }
        let token = token.renew();
        let side = Side {
            cells,
            waiting: false,
            token,
        };
        Ok(Reclaimed {
            cells: self,
            waker,
            side,
        })
    }

    /// The handle goes away. It gets what it has to drop.
    #[cfg_attr(verus_only, verus_spec(out => requires self.is_sound(), side.is_of(self), ensures out.is_from(self)))]
    pub(super) fn detach(&self, side: Side<W>) -> Finished<'_, S, W> {
        self.check(&side);
        let Side { waiting, token, .. } = side;
        #[cfg(verus_only)]
        proof_decl! { let tracked rights: Rights<W>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(rights) }
        let _token = token.open();
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse { stage: None, run: None, waker: rights.waker, view: rights.view, ended: None }; }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse) }
        let old = self.word.apply(Op::Detach);
        let done = state::is_done(old);
        let mut waker = None;
        if !(done && waiting) {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.waker.tracked_take()), Tracked(None) }
            let own = Owned::new(&self.waker);
            waker = Some(own);
        }
        let mut stage = None;
        if done {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }
            let own = Owned::new(&self.stage);
            stage = Some(own);
        }
        let released = Finished { waker, stage };
        #[cfg(verus_only)]
        proof! { assert(released.stage is Some == bit(old, state::DONE)); }
        released
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<'a, S, W> Reclaimed<'a, S, W> {
    /// Let the end of the task call the waker, or get the output if it came first. The
    /// waker then comes back as well.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), self.cells().rings(self.value()),
        ensures match out {
            Ok(side) => side.is_of(self.cells()),
            Err(missed) => missed.is_from(self.cells()) && missed.waker is Some,
        }
    ))]
    #[inline(always)]
    pub(super) fn arm(self) -> Result<Side<W>, Missed<'a, S, W>> {
        let Self { cells, waker, side } = self;
        let Side {
            cells: address,
            token,
            ..
        } = side;
        #[cfg(verus_only)]
        proof_decl! { let tracked rights: Rights<W>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(rights) }
        let token = token.open();
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse { stage: None, run: None, waker: rights.waker, view: rights.view, ended: None }; let tracked access: Rest<W>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(access) }
        waker.end();
        #[cfg(verus_only)]
        proof! { purse.waker = access.access; }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse) }
        let old = cells.word.apply(Op::Join);
        if state::is_done(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }
            let stage = Owned::new(&cells.stage);
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.waker.tracked_take()), Tracked(None) }
            let own = Owned::new(&cells.waker);
            let waker = Some(own);
            return Err(Missed { stage, waker });
        }
        #[cfg(verus_only)]
        proof_with! { Tracked(purse.waker), Tracked(purse.view.tracked_take()) }
        let token = token.renew();
        Ok(Side {
            cells: address,
            waiting: true,
            token,
        })
    }

    /// Keep the waker and wait for nothing.
    #[cfg_attr(verus_only, verus_spec(out => requires self.is_sound(), ensures out.is_of(self.cells())))]
    pub(super) fn keep(self) -> Side<W> {
        let Self { waker, side, .. } = self;
        let Side {
            cells,
            waiting,
            token,
        } = side;
        #[cfg(verus_only)]
        proof_decl! { let tracked rights: Rights<W>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(rights) }
        let token = token.open();
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse { stage: None, run: None, waker: rights.waker, view: rights.view, ended: None }; let tracked access: Rest<W>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(access) }
        waker.end();
        #[cfg(verus_only)]
        proof! { purse.waker = access.access; }
        #[cfg(verus_only)]
        proof_with! { Tracked(purse.waker), Tracked(purse.view.tracked_take()) }
        let token = token.renew();
        Side {
            cells,
            waiting,
            token,
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<'a, S, W> Running<'a, S, W> {
    /// Use the future. Nothing of it can leave the closure.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).is_sound(), forall|value: &mut S| *value == old(self).value() ==> #[trigger] access.requires((value,)),
        ensures final(self).is_sound(), final(self).cells() == old(self).cells(), did(access, old(self).value(), final(self).value(), out),
    ))]
    #[inline(always)]
    pub(super) fn with<R>(&mut self, access: impl FnOnce(&mut S) -> R) -> R {
        self.stage.with(access)
    }

    /// The output has replaced the future, and this right keeps others from the stage until the task
    /// is done for good.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound(), has_output(self.value())))]
    #[inline(always)]
    fn retired(&self) -> Retired {
        Retired(())
    }

    /// The poll returned pending. True means that the caller still has the duty to queue
    /// the task. Otherwise somebody else can have it from here on.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    #[inline(always)]
    pub(super) fn pause(self) -> bool {
        let Self { cells, stage } = self;
        #[cfg(verus_only)]
        proof_decl! { let tracked rest: Rest<S>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(rest) }
        stage.end();
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse { stage: rest.access, run: rest.run, waker: None, view: None, ended: None }; }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse) }
        let old = cells.word.apply(Op::Pause);
        state::must_requeue(old)
    }

    /// The future is destroyed and the output is stored.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), has_output(self.value()),
        ensures out.is_from(self.cells()), out.waker is Some ==> self.cells().rings(out.waker->0.value()),
    ))]
    #[inline(always)]
    pub(super) fn finish(self) -> Finished<'a, S, W> {
        let Self { cells, stage } = self;
        #[cfg(verus_only)]
        proof_decl! { let tracked rest: Rest<S>; }
        #[cfg(verus_only)]
        proof_with! { => Tracked(rest) }
        stage.end();
        #[cfg(verus_only)]
        proof_decl! { let tracked mut purse: Purse<S, W> = Purse { stage: rest.access, run: rest.run, waker: None, view: None, ended: None }; }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut purse) }
        let old = cells.word.apply(Op::Finish);
        let mut waker = None;
        if state::must_notify(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.waker.tracked_take()), Tracked(None) }
            let own = Owned::new(&cells.waker);
            waker = Some(own);
        }
        let mut stage = None;
        if state::must_discard(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }
            let own = Owned::new(&cells.stage);
            stage = Some(own);
        }
        // Whoever waits is called, and an output that nobody wants is dropped.
        let released = Finished { waker, stage };
        #[cfg(verus_only)]
        proof! {
            assert(purse.waker is None && purse.stage is None);
            assert(released.stage is Some == !bit(old, state::HANDLE));
        }
        released
    }
}

/// The outcome of a poll of the handle. The values that it replaced are code of a user, so the
/// caller drops them.
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Waited<'a, S, K, P> {
    /// The end of the task calls the new waker.
    Pending(Option<K>),
    /// The output is there. Nobody calls a waker. The last one was still in the cell.
    Ready(Owned<'a, S>, Option<K>, Option<K>),
    /// The new waker could not be made. The handle is as before.
    Failed(P),
}

#[cfg_attr(verus_only, verus_verify)]
impl<'a, S, K> Missed<'a, S, Option<K>> {
    /// The output and the waker, which leaves the cell empty.
    #[cfg_attr(verus_only, verus_spec(out => requires self.is_whole(), ensures out.0 == self.stage, out.1 == (match self.waker { Some(own) => own.value(), None => None })))]
    #[inline(always)]
    fn open(self) -> (Owned<'a, S>, Option<K>) {
        let Self { stage, waker } = self;
        match waker {
            Some(mut own) => (stage, own.replace(None)),
            None => (stage, None),
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<S, K> Cells<S, Option<K>> {
    /// Take the output, or leave a waker for the end. `same` says whether the present one will
    /// do, and `clone` makes the new one.
    #[cfg_attr(verus_only, verus_spec(out =>
        // Whoever has seen that the task is done gets the output.
        with Tracked(ended): Tracked<Option<Ended>>
        requires
            self.is_sound(), *old(slot) is Some, (*old(slot))->0.is_of(self), clone.requires(()), ended is Some ==> self.knows(ended->0),
            forall|waker: &K| #[trigger] same.requires((waker,)),
            forall|w: Option<K>| #[trigger] self.rings(w) == (w is Some),
        ensures match out {
            Waited::Ready(stage, _, _) => *final(slot) is None && self.owns_stage(&stage) && has_output(stage.value()),
            _ => *final(slot) is Some && (*final(slot))->0.is_of(self) && ended is None,
        },
    ))]
    #[inline(always)]
    pub(super) fn wait<P>(
        &self,
        slot: &mut Option<Side<Option<K>>>,
        same: impl FnOnce(&K) -> bool,
        clone: impl FnOnce() -> Result<K, P>,
    ) -> Waited<'_, S, K, P> {
        let Some(side) = slot.take() else { broken() };
        #[cfg(verus_only)]
        proof_with! { Tracked(ended) }
        let reclaimed = self.reclaim(side);
        let mut own = match reclaimed {
            Ok(own) => own,
            Err(missed) => {
                let (stage, left) = missed.open();
                return Waited::Ready(stage, None, left);
            }
        };
        let mut old = None;
        if !own.waker.holds(same) {
            match clone() {
                Ok(new) => old = own.waker.replace(Some(new)),
                Err(panic) => {
                    *slot = Some(own.keep());
                    return Waited::Failed(panic);
                }
            }
        }
        match own.arm() {
            Ok(side) => {
                *slot = Some(side);
                Waited::Pending(old)
            }
            Err(missed) => {
                let (stage, left) = missed.open();
                Waited::Ready(stage, old, left)
            }
        }
    }

    /// Take the waker back without a new one, or the output if the task is done.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), *old(slot) is Some, (*old(slot))->0.is_of(self),
        ensures match out {
            Ok(_) => *final(slot) is Some && (*final(slot))->0.is_of(self),
            Err((stage, _)) => *final(slot) is None && self.owns_stage(&stage) && has_output(stage.value()),
        },
    ))]
    pub(super) fn forget(
        &self,
        slot: &mut Option<Side<Option<K>>>,
    ) -> Result<Option<K>, (Owned<'_, S>, Option<K>)> {
        let Some(side) = slot.take() else { broken() };
        #[cfg(verus_only)]
        proof_with! { Tracked(None) }
        let reclaimed = self.reclaim(side);
        match reclaimed {
            Ok(mut own) => {
                let waker = own.waker.replace(None);
                *slot = Some(own.keep());
                Ok(waker)
            }
            Err(missed) => Err(missed.open()),
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<'a, S, K> Running<'a, S, Option<K>> {
    /// The end, after the future was destroyed. `finished` runs before anybody can see it.
    /// Returns the waker to call, and the output if nobody wants it.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), has_output(output), forall|retired: Retired| #[trigger] finished.requires((retired,)),
            forall|w: Option<K>| #[trigger] self.cells().rings(w) == (w is Some),
        ensures out.1 is Some ==> self.cells().owns_stage(&out.1->0) && has_output(out.1->0.value()),
    ))]
    #[inline(always)]
    pub(super) fn end(
        mut self,
        output: S,
        finished: impl FnOnce(Retired),
    ) -> (Option<K>, Option<Owned<'a, S>>) {
        #[cfg(verus_only)]
        proof_decl! { let ghost cells = self.cells(); }
        self.stage.set(output);
        let retired = self.retired();
        finished(retired);
        let Finished { waker, stage } = self.finish();
        let waker = match waker {
            Some(mut own) => {
                #[cfg(verus_only)]
                proof! { assert(cells.rings(own.value())); }
                let waker = own.replace(None);
                #[cfg(verus_only)]
                proof! { assert(waker is Some); }
                waker
            }
            None => None,
        };
        (waker, stage)
    }
}
