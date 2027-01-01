//! The memory of a task that is neither atomic nor constant. The access to a cell and its
//! `Sync` are two of the three unsafe places of a task.
#![allow(unsafe_code)]
use crate::moving_core::sys::cell::UnsafeCell;

/// The place of a value, to tell tasks apart.
pub(crate) fn address<T>(of: &T) -> usize {
    std::ptr::from_ref(of).addr()
}

/// Made once with each task, for its handle. It is empty, and Verus keeps there what the
/// handle owns. `W` is the content of the cell with the waker.
pub(crate) struct Token<W>(std::marker::PhantomData<fn() -> W>);

impl<W> Token<W> {
    /// Only `Cells::new` calls this.
    pub(crate) fn new() -> Self {
        Self(std::marker::PhantomData)
    }

    /// Verus takes out here what the handle owns, for an operation, and puts the rest back
    /// in `renew`.
    #[inline(always)]
    pub(crate) fn open(self) -> Self {
        self
    }

    /// See `open`.
    #[inline(always)]
    pub(crate) fn renew(self) -> Self {
        self
    }
}

pub(crate) struct Cell<T>(UnsafeCell<T>);

// SAFETY: the value is reached through `Owned` only. That exists once at a time, on
// any thread, so the value moves between threads but is never shared.
unsafe impl<T: Send> Sync for Cell<T> {}

impl<T> Cell<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }
}

/// The exclusive access to a cell. See the contract of the module.
pub(crate) struct Owned<'a, T>(&'a Cell<T>);

impl<'a, T> Owned<'a, T> {
    /// The caller has just received the cell by an operation on the word.
    #[inline(always)]
    pub(crate) fn new(cell: &'a Cell<T>) -> Self {
        Self(cell)
    }

    #[inline(always)]
    pub(crate) fn with<R>(&mut self, access: impl FnOnce(&mut T) -> R) -> R {
        // SAFETY: this is the only right to the cell, and it is borrowed exclusively
        // until `access` returns. The cell lives as long as the right.
        (self.0).0.with_mut(|value| access(unsafe { &mut *value }))
    }

    /// Give the cell up.
    #[inline(always)]
    pub(crate) fn end(self) {}

    /// Drop the value where it is, and put another one there.
    #[inline(always)]
    pub(crate) fn set(&mut self, value: T) {
        self.with(|place| *place = value);
    }
}

impl<K> Owned<'_, Option<K>> {
    #[inline(always)]
    pub(crate) fn replace(&mut self, value: Option<K>) -> Option<K> {
        self.with(|place| std::mem::replace(place, value))
    }

    /// False if there is no value.
    #[inline(always)]
    pub(crate) fn holds(&mut self, test: impl FnOnce(&K) -> bool) -> bool {
        self.with(|place| place.as_ref().is_some_and(test))
    }
}
