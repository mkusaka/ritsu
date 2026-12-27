//! Who may touch the cells of a task. No unsafe code is here, but **this file is trusted
//! like unsafe code**: each function that makes an [`Owned`] promises that nobody else has
//! one for that cell.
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
//! | [`Cells::reclaim`] | The handle sees DONE, or clears JOINING before it | stage, or waker |
//! | [`Reclaimed::arm`] | The handle sets JOINING and finds DONE | stage |
//! | [`Cells::detach`] | The handle clears HANDLE and JOINING | stage after DONE, waker unless it was given to the end |
//!
//! **A right ends before the operation that gives its cell away becomes visible.** `pause`,
//! `finish` and `arm` take the right by value and drop the access before they touch the
//! word. A caller can neither keep the access, because its field is private and nothing
//! leaves the closure of `with`, nor exchange it with that of another task.
//! `tests/rights.rs` shows that these programs do not compile. `proofs/task_state.rs` proves for any number of threads that these
//! operations never give one cell to two owners. The one [`Side`] of a task is made
//! together with its allocation, and only it can act for the handle.
//!
//! A [`Side`] on the wrong task can only come from a fault of this crate, since users never
//! see one. It ends the process.
use super::{
    broken,
    cell::{Cell, Owned, Token},
    word::Word,
};
use crate::state::{self, Op};
use std::sync::Arc;

/// The shared part of a task. `S` is its stage and `W` the waker of its handle.
pub(super) struct Cells<S, W> {
    word: Word<S, W>,
    waker: Cell<W>,
    stage: Cell<S>,
}

/// The handle side of one task. Made once, in [`place`].
pub(super) struct Side {
    /// The address of its cells. They cannot move or be freed while the handle keeps the
    /// task alive.
    cells: usize,
    /// JOINING was set and not taken back.
    waiting: bool,
    #[allow(
        dead_code,
        reason = "it is empty and only shows that a side is made once"
    )]
    token: Token<()>,
}

/// Allocate a task and make the one side of its handle.
pub(super) fn place<T, S, W>(task: T, cells: fn(&T) -> &Cells<S, W>) -> (Arc<T>, Side) {
    let task = Arc::new(task);
    let side = Side {
        cells: std::ptr::from_ref(cells(&task)).addr(),
        waiting: false,
        token: Token::new(),
    };
    (task, side)
}

/// The execution right while the task runs.
pub(super) struct Running<'a, S, W> {
    cells: &'a Cells<S, W>,
    /// Private, or the stages of two running tasks could be swapped. Pausing one would then
    /// leave a right to its future in the other.
    stage: Owned<'a, S>,
}

/// What the end of a task leaves to the one who ended it.
pub(super) struct Finished<'a, S, W> {
    /// The waker to call.
    pub(super) waker: Option<Owned<'a, W>>,
    /// The output that nobody wants.
    pub(super) stage: Option<Owned<'a, S>>,
}

/// The handle has its waker back.
pub(super) struct Reclaimed<'a, S, W> {
    cells: &'a Cells<S, W>,
    /// Private for the same reason.
    waker: Owned<'a, W>,
    side: Side,
}

impl<S, W> Cells<S, W> {
    pub(super) fn new(stage: S, waker: W) -> Self {
        Self {
            word: Word::new(),
            waker: Cell::new(waker),
            stage: Cell::new(stage),
        }
    }

    /// Whether the caller now has the duty to queue the task.
    #[inline(always)]
    pub(super) fn wake(&self) -> bool {
        state::must_queue(self.word.apply(Op::Wake))
    }

    /// The same, and the next run destroys the future.
    #[inline(always)]
    pub(super) fn abort(&self) -> bool {
        state::must_queue(self.word.apply(Op::Abort))
    }

    pub(super) fn is_done(&self) -> bool {
        state::is_done(self.word.load())
    }

    /// Start to run a queued task. True asks to destroy the future. In every other state
    /// somebody else owns the future or it is gone, and the process ends.
    #[inline(always)]
    pub(super) fn begin(&self) -> (Running<'_, S, W>, bool) {
        let mut old = self.word.load();
        // Wakes, aborts and the handle change other bits, so then this tries again. Only the
        // caller can change these. A plain addition would show the output to others in a
        // wrong state, before the mistake is noticed.
        while state::can_begin(old) {
            match self.word.try_apply(Op::Begin, old) {
                Ok(_) => {
                    let running = Running {
                        cells: self,
                        stage: Owned::new(&self.stage),
                    };
                    return (running, state::must_cancel(old));
                }
                Err(now) => old = now,
            }
        }
        broken()
    }

    fn check(&self, side: &Side) {
        if side.cells != std::ptr::from_ref(self).addr() {
            broken();
        }
    }

    /// Take the waker back, or the output if the task is done. The output goes out once,
    /// because the side is used up.
    #[inline(always)]
    pub(super) fn reclaim(&self, side: Side) -> Result<Reclaimed<'_, S, W>, Owned<'_, S>> {
        self.check(&side);
        if self.is_done() || side.waiting && state::is_done(self.word.apply(Op::Leave)) {
            return Err(Owned::new(&self.stage));
        }
        Ok(Reclaimed {
            cells: self,
            waker: Owned::new(&self.waker),
            side: Side {
                waiting: false,
                ..side
            },
        })
    }

    /// The handle goes away. It gets what it has to drop.
    pub(super) fn detach(&self, side: Side) -> Finished<'_, S, W> {
        self.check(&side);
        let done = state::is_done(self.word.apply(Op::Detach));
        Finished {
            waker: (!(done && side.waiting)).then(|| Owned::new(&self.waker)),
            stage: done.then(|| Owned::new(&self.stage)),
        }
    }
}

impl<'a, S, W> Running<'a, S, W> {
    /// Use the future. Nothing of it can leave the closure.
    #[inline(always)]
    pub(super) fn with<R>(&mut self, access: impl FnOnce(&mut S) -> R) -> R {
        self.stage.with(access)
    }

    /// The poll returned pending. True means that the caller still has the duty to queue
    /// the task. Otherwise somebody else can have it from here on.
    #[inline(always)]
    pub(super) fn pause(self) -> bool {
        let Self { cells, stage } = self;
        stage.end();
        state::must_requeue(cells.word.apply(Op::Pause))
    }

    /// The future is destroyed and the output is stored.
    #[inline(always)]
    pub(super) fn finish(self) -> Finished<'a, S, W> {
        let Self { cells, stage } = self;
        stage.end();
        let old = cells.word.apply(Op::Finish);
        Finished {
            waker: state::must_notify(old).then(|| Owned::new(&cells.waker)),
            stage: state::must_discard(old).then(|| Owned::new(&cells.stage)),
        }
    }
}

impl<'a, S, W> Reclaimed<'a, S, W> {
    /// Use the waker.
    #[inline(always)]
    pub(super) fn with<R>(&mut self, access: impl FnOnce(&mut W) -> R) -> R {
        self.waker.with(access)
    }

    /// Let the end of the task call the waker, or get the output if it came first. The
    /// waker is then dropped with the task.
    #[inline(always)]
    pub(super) fn arm(self) -> Result<Side, Owned<'a, S>> {
        let Self { cells, waker, side } = self;
        waker.end();
        if state::is_done(cells.word.apply(Op::Join)) {
            return Err(Owned::new(&cells.stage));
        }
        Ok(Side {
            waiting: true,
            ..side
        })
    }

    /// Keep the waker and wait for nothing.
    pub(super) fn keep(self) -> Side {
        self.side
    }
}
