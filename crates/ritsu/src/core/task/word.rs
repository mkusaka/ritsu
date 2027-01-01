//! The atomic word of a task. Each operation is one of `state` and nothing else.
//!
//! All of them are SeqCst, so that the next owner of a cell sees what the last one wrote.
//! Weaker ones have the same instructions, see `docs/task-core-prototype.md`.
use crate::moving_core::{
    state::{self, Change, Op},
    sys::sync::atomic::{AtomicU32, Ordering::SeqCst},
};
use std::marker::PhantomData;

/// The word that decides who owns a cell with an `S` and one with a `W`.
pub(crate) struct Word<S, W> {
    bits: AtomicU32,
    cells: PhantomData<fn() -> (S, W)>,
}

impl<S, W> Word<S, W> {
    pub(crate) fn new() -> Self {
        Self {
            bits: AtomicU32::new(state::START),
            cells: PhantomData,
        }
    }

    pub(crate) fn load(&self) -> u32 {
        self.bits.load(SeqCst)
    }

    /// Returns the word before.
    #[inline(always)]
    pub(crate) fn apply(&self, op: Op) -> u32 {
        match state::word_change(op) {
            Change::Set(bits) => self.bits.fetch_or(bits, SeqCst),
            Change::Clear(bits) => self.bits.fetch_and(!bits, SeqCst),
            Change::Add(bits) => self.bits.fetch_add(bits, SeqCst),
        }
    }

    /// The same if the word is still `old`. It can also fail for no reason.
    #[inline(always)]
    pub(crate) fn try_apply(&self, op: Op, old: u32) -> Result<u32, u32> {
        let new = state::word_after(state::word_change(op), old);
        self.bits.compare_exchange_weak(old, new, SeqCst, SeqCst)
    }
}
