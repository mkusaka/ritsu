//! The one atomic word of a task.
//!
//! Every change is a single read-modify-write operation that always succeeds. The
//! functions below say what it does to the word and what the caller then has to do.
//! `proofs/task_state.rs` verifies them for any number of threads.
//!
//! | Bit | Meaning |
//! | --- | --- |
//! | QUEUED | A wake was accepted and no poll has begun since |
//! | RUNNING | Somebody polls or destroys the future |
//! | DONE | The future is gone and the output is stored. Final |
//! | ABORT | The next holder of the right destroys the future instead of polling it |
//! | HANDLE | The handle exists and wants the output |
//! | JOINING | The waker in the task belongs to the one who sets DONE |
//!
//! **The execution right** is not a bit but a value, `Runnable`. It exists exactly
//! while QUEUED or RUNNING is set and DONE is not. The caller whose wake sets the
//! first of these bits creates it. Nobody else touches the future.
#[cfg(verus_only)]
use super::{change_of, changed, gains_right, may_begin};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub const QUEUED: u32 = 1;
#[cfg_attr(verus_only, verus_verify)]
pub const RUNNING: u32 = 2;
#[cfg_attr(verus_only, verus_verify)]
pub const DONE: u32 = 4;
#[cfg_attr(verus_only, verus_verify)]
pub const ABORT: u32 = 8;
#[cfg_attr(verus_only, verus_verify)]
pub const HANDLE: u32 = 16;
#[cfg_attr(verus_only, verus_verify)]
pub const JOINING: u32 = 32;

/// A new task is queued, and its handle exists.
#[cfg_attr(verus_only, verus_verify)]
pub const START: u32 = QUEUED | HANDLE;

/// What can happen to a task.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// By anyone: something changed that the future waits for.
    Wake,
    /// By anyone: destroy the future.
    Abort,
    /// By the holder of the right: take the wake and start to poll.
    Begin,
    /// By the holder: the poll returned pending.
    Pause,
    /// By the holder: the future is destroyed and the output is stored.
    Finish,
    /// By the handle: put the waker in the task to use.
    Join,
    /// By the handle: take the waker back.
    Leave,
    /// By the handle: give up the output and the waker.
    Detach,
}

/// The atomic operation for an [`Op`].
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Set(u32),
    Clear(u32),
    /// Swap two bits with one addition. It needs no loop on any processor.
    Add(u32),
}

/// The atomic operation for an [`Op`].
#[cfg_attr(verus_only, verus_spec(out => ensures out == change_of(op)))]
#[inline(always)]
pub const fn word_change(op: Op) -> Change {
    #[cfg(verus_only)]
    proof! { assert(1u32 | 8 == 9 && 16u32 | 32 == 48) by(bit_vector); }
    match op {
        Op::Wake => Change::Set(QUEUED),
        Op::Abort => Change::Set(QUEUED | ABORT),
        Op::Begin => Change::Add(RUNNING - QUEUED),
        Op::Pause => Change::Clear(RUNNING),
        Op::Finish => Change::Add(DONE - RUNNING),
        Op::Join => Change::Set(JOINING),
        Op::Leave => Change::Clear(JOINING),
        Op::Detach => Change::Clear(HANDLE | JOINING),
    }
}

/// Whether the right may run at all. If not, memory safety is already lost and the
/// process has to end.
#[cfg_attr(verus_only, verus_spec(out => ensures out == may_begin(old)))]
#[inline(always)]
pub const fn can_begin(old: u32) -> bool {
    #[cfg(verus_only)]
    proof! { assert((1u32 | 2) | 4 == 7) by(bit_vector); }
    old & (QUEUED | RUNNING | DONE) == QUEUED
}

/// After Wake and Abort: the caller now holds the right and has to queue it.
#[cfg_attr(verus_only, verus_spec(out => ensures out == gains_right(old)))]
#[inline(always)]
pub const fn must_queue(old: u32) -> bool {
    #[cfg(verus_only)]
    proof! { assert((1u32 | 2) | 4 == 7) by(bit_vector); }
    old & (QUEUED | RUNNING | DONE) == 0
}

/// After Begin: destroy the future instead of polling it.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (old & ABORT != 0)))]
#[inline(always)]
pub const fn must_cancel(old: u32) -> bool {
    old & ABORT != 0
}

/// After Pause: a wake came during the poll, so the caller keeps the right and has
/// to queue it again. Otherwise the right is gone.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (old & QUEUED != 0)))]
#[inline(always)]
pub const fn must_requeue(old: u32) -> bool {
    old & QUEUED != 0
}

/// After Finish: the caller owns the waker and has to call it.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (old & JOINING != 0)))]
#[inline(always)]
pub const fn must_notify(old: u32) -> bool {
    old & JOINING != 0
}

/// After Finish: nobody else will take the output, so the caller drops it.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (old & HANDLE == 0)))]
#[inline(always)]
pub const fn must_discard(old: u32) -> bool {
    old & HANDLE == 0
}

/// After Join, Leave and Detach: the output belongs to the handle.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (old & DONE != 0)))]
#[inline(always)]
pub const fn is_done(old: u32) -> bool {
    old & DONE != 0
}

/// The word after an operation, for models and tests.
#[cfg_attr(verus_only, verus_spec(out => ensures out == changed(change, old)))]
pub const fn word_after(change: Change, old: u32) -> u32 {
    match change {
        Change::Set(bits) => old | bits,
        Change::Clear(bits) => old & !bits,
        Change::Add(bits) => old.wrapping_add(bits),
    }
}
