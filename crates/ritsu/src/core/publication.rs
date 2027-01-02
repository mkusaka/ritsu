#[cfg(verus_only)]
use vstd::prelude::*;

/// A task was added to the queue of this worker, which may not know it. Whoever adds one gets
/// this under the lock of the queue, and has to use it up.
#[must_use = "the worker may sleep and has to be told"]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Queued {
    pub(super) worker: usize,
}

#[cfg(verus_only)]
verus! {
impl Queued {
    pub(super) open spec fn target(&self) -> usize { self.worker }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Queued {
    /// Only for the place that adds tasks to a queue.
    #[cfg_attr(verus_only, verus_spec(out => ensures out.target() == worker))]
    pub(crate) fn at(worker: usize) -> Self {
        Self { worker }
    }

    /// Consume the guard before returning the obligation to the publisher.
    #[cfg_attr(verus_only, verus_spec(out => ensures out.target() == self.target()))]
    pub(crate) fn after_unlock<G>(self, _guard: G) -> Self {
        self
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.target()))]
    pub(crate) fn worker(&self) -> usize {
        self.worker
    }

    /// The worker itself added the task. It looks into its queue before it sleeps.
    #[cfg_attr(verus_only, verus_spec())]
    pub(crate) fn by_itself(self) {}
}
