//! Queue rights passed between scheduling and sleep.
use std::marker::PhantomData;

pub(crate) struct Me(pub(crate) usize);
impl Me {
    pub(crate) fn worker(&self) -> usize {
        self.0
    }
}
#[must_use = "a remote enqueue owes a notification"]
pub(crate) struct Queued(pub(crate) usize);
impl Queued {
    pub(crate) fn at(worker: usize) -> Self {
        Self(worker)
    }
    pub(crate) fn by_itself(self) {}
}
#[must_use = "the caller took this worker's bit and owes a ring"]
pub(crate) struct Wake {
    pub(crate) worker: usize,
}
#[must_use = "nobody may know of the spare work"]
pub(crate) struct Attend;
#[must_use = "check for spare work"]
pub(crate) struct Pile {
    pub(crate) worker: usize,
    pub(crate) spare: bool,
}
impl Pile {
    pub(crate) fn grown(worker: usize, movable: usize) -> Self {
        Self {
            worker,
            spare: movable >= 2,
        }
    }
    pub(crate) fn behind(worker: usize, movable: usize) -> Self {
        Self {
            worker,
            spare: movable != 0,
        }
    }
}
/// Only valid while the queue lock is held.
pub(crate) struct Empty<'a>(pub(crate) usize, PhantomData<&'a mut ()>);
impl<'a> Empty<'a> {
    pub(crate) fn seen<T>(worker: usize, _lock: &'a mut T) -> Self {
        Self(worker, PhantomData)
    }
}
