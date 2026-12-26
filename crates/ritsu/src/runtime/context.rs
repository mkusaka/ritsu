//! The runtime that owns the current thread, for tasks without a handle.
use super::Spawner;
use std::{cell::RefCell, fmt};

thread_local! {
    static CURRENT: RefCell<Option<Spawner>> = const { RefCell::new(None) };
}

/// The current thread does not belong to a runtime.
///
/// Returned by [`Spawner::current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoRuntime;

impl fmt::Display for NoRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not called from a runtime worker or Runtime::block_on")
    }
}

impl std::error::Error for NoRuntime {}

pub(super) fn current() -> Result<Spawner, NoRuntime> {
    // The slot is gone while the thread runs its last local destructors.
    CURRENT
        .try_with(|slot| slot.borrow().clone())
        .ok()
        .flatten()
        .ok_or(NoRuntime)
}

/// Restores the enclosing runtime on drop, including during unwinding.
pub(super) struct Entered(Option<Spawner>);

pub(super) fn enter(spawner: Spawner) -> Entered {
    Entered(CURRENT.replace(Some(spawner)))
}

impl Drop for Entered {
    fn drop(&mut self) {
        drop(CURRENT.replace(self.0.take()));
    }
}
