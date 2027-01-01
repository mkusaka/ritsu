//! Parts of Ritsu for its own tests and measurements.
//!
//! **Unstable.** Names and behavior can change in any version. The feature `internals`
//! opens this module and is off by default. If your program needs something from here,
//! please open an issue.
pub use crate::{
    primitives::{
        registration::{AtomicWaker, WaitQueue},
        signals::{Parker, Unparker},
    },
    sim::completion::{Completion, Driver, Id},
    stream::simulated::from_sim_interval,
};

pub use crate::executor::{LocalPoller, LocalQueue};
/// Use the same local FIFO with the model shell’s private driver.
pub fn local_executor<P: LocalPoller>(poller: P, interrupt: std::task::Waker) -> LocalQueue<P> {
    LocalQueue::external(poller, interrupt)
}
/// Access to cooperative budget accounting.
pub mod budget {
    use std::task::{Context, Poll};

    /// Give the next poll on this thread its units.
    #[inline]
    pub fn reset() {
        crate::coop::reset();
    }
    /// Poll something with units of its own, and give the rest back to the poll around it.
    pub fn scoped<T>(poll: impl FnOnce() -> T) -> T {
        crate::coop::scoped(poll)
    }
    /// Pending if the units are used up. The task is then woken at once. Call this before an
    /// operation takes anything.
    #[inline]
    pub fn poll_available(cx: &mut Context<'_>) -> Poll<()> {
        crate::coop::poll_available(cx)
    }
    /// Whether a read has to ask its source, see [`crate::coop::look`].
    #[inline]
    pub fn looks() -> bool {
        crate::coop::looks()
    }
    /// Charge an operation that has completed.
    #[inline]
    pub fn spend() {
        crate::coop::spend();
    }
}

/// A test clock that drives the tasks of another executor.
#[cfg(feature = "test-clock")]
pub mod test_clock {
    use crate::time::TestClock;
    use std::future::Future;

    #[doc(inline)]
    pub use crate::io::time::Others;

    /// The clock of the caller, if it runs under one.
    pub fn current() -> Option<TestClock> {
        TestClock::current()
    }

    /// Drive a future and advance the clock when idle. Unlike `TestClock::run_until`, this
    /// does not install the clock. Poll the result under `clock.enter` or `clock.scope`.
    /// `others` reports whether other tasks can run. If they are busy, wake the result
    /// once they are not.
    pub fn drive<'a, F: Future + 'a>(
        clock: &'a TestClock,
        future: F,
        others: impl FnMut() -> Others + 'a,
    ) -> impl Future<Output = F::Output> + 'a {
        clock.drive(future, others)
    }
}

/// The names of the futures with [`crate::diagnostics::instrument`] that one thread polls or
/// destroys, for others to read.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub struct Labels(std::sync::Arc<crate::diagnostics::Labels>);

#[cfg(feature = "diagnostics")]
impl Labels {
    /// The names that this thread has from now on.
    pub fn publish(&self) {
        crate::diagnostics::label_thread(self.0.clone());
    }
    /// The innermost one now.
    pub fn innermost(&self) -> Option<&'static str> {
        self.0.lock().unwrap().last().copied()
    }
}

/// What `JoinSet` is made of, for any kind of handle.
pub mod children {
    pub use crate::runtime::children::{Completion, Member, ReadySet};
    pub use verus_memory::Key;
}

/// What `SupervisorHandle::add_spawned` does with the handle of a task.
pub mod spawned {
    pub use crate::supervisor::spawned::{watch, Abortable};
}

/// The error of a task that panicked with this payload.
pub fn panicked(payload: Box<dyn std::any::Any + Send>) -> crate::JoinError {
    crate::JoinError::panic(payload)
}

/// An experiment with a queue of seven places. [`crate::channel::mpsc`] is the one to
/// use.
pub mod mailbox {
    pub use crate::mailbox::{
        channel, Receiver, RecvError, SendError, Sender, TryRecvError, TrySendError, CAPACITY,
    };
}
