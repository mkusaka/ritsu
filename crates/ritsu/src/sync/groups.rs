use crate::primitives::{wake_batch, RegisteredTickets, Ticket};
use crate::sys::sync::Mutex;
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

#[path = "group_steps.rs"]
mod group_steps;
use group_steps::{add_work, arrives_last, finish_work, leave_group, work_ready};

/// A reusable meeting point for a fixed number of tasks.
///
/// [`Barrier::wait`] completes once `target` tasks are waiting. Dropping a
/// pending wait withdraws it from the current round.
pub struct Barrier {
    target: usize,
    queue: Mutex<RegisteredTickets>,
}
/// The outcome of [`Barrier::wait`].
#[derive(Debug)]
pub struct BarrierWaitResult(bool);
impl BarrierWaitResult {
    /// Whether this task was the last to arrive. True for one task per round.
    pub fn is_leader(&self) -> bool {
        self.0
    }
}

impl Barrier {
    /// Create a barrier for this many tasks. Zero acts like one.
    pub fn new(target: usize) -> Self {
        Self {
            target: target.max(1),
            queue: Mutex::new(RegisteredTickets::default()),
        }
    }

    /// Wait for the round to fill. The last arrival is the leader.
    ///
    /// The wait counts from its first poll. Earlier participants remain ready even
    /// if another round starts before their next poll.
    pub async fn wait(&self) -> BarrierWaitResult {
        Arrival {
            barrier: self,
            ticket: None,
        }
        .await
    }
}

struct Arrival<'a> {
    barrier: &'a Barrier,
    ticket: Option<Ticket>,
}
impl Future for Arrival<'_> {
    type Output = BarrierWaitResult;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let observer = cx.waker().clone();
        let mut queue = this.barrier.queue.lock().unwrap();
        if arrives_last(queue.len(), this.barrier.target, this.ticket.is_some()) {
            let batch = queue.batch();
            drop(queue);
            wake_batch(batch.into_values());
            return Poll::Ready(BarrierWaitResult(true));
        }
        let registered = this.ticket.is_some();
        let (ready, old) = queue.poll_retry(&mut this.ticket, observer, registered);
        drop(queue);
        crate::primitives::retire_observer(old);
        if ready {
            Poll::Ready(BarrierWaitResult(false))
        } else {
            Poll::Pending
        }
    }
}
impl Drop for Arrival<'_> {
    fn drop(&mut self) {
        if let Some(id) = leave_group(&mut self.ticket) {
            let old = self.barrier.queue.lock().unwrap().remove(id);
            crate::primitives::retire_observer(old);
        }
    }
}

#[derive(Default)]
struct Work {
    remaining: usize,
    queue: RegisteredTickets,
}
type Shared = Arc<Mutex<Work>>;

fn finish(shared: &Mutex<Work>) -> bool {
    let mut state = shared.lock().unwrap();
    if !finish_work(&mut state.remaining) {
        return false;
    }
    let batch = state.queue.batch();
    drop(state);
    wake_batch(batch.into_values());
    true
}

struct Completion<'a> {
    shared: &'a Mutex<Work>,
    ticket: Option<Ticket>,
}
impl Future for Completion<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        let observer = cx.waker().clone();
        let mut state = this.shared.lock().unwrap();
        let complete = work_ready(state.remaining, this.ticket.is_some());
        let (ready, old) = state.queue.poll_retry(&mut this.ticket, observer, complete);
        drop(state);
        crate::primitives::retire_observer(old);
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
impl Drop for Completion<'_> {
    fn drop(&mut self) {
        if let Some(id) = leave_group(&mut self.ticket) {
            let old = self.shared.lock().unwrap().queue.remove(id);
            crate::primitives::retire_observer(old);
        }
    }
}

// An owner already behind an Arc can embed this state directly.
pub(crate) struct InlineLatch(Mutex<Work>);
impl InlineLatch {
    pub fn new(count: usize) -> Self {
        Self(Mutex::new(Work {
            remaining: count,
            ..Work::default()
        }))
    }
    pub fn remaining(&self) -> usize {
        self.0.lock().unwrap().remaining
    }

    /// Return true only on the transition from one to zero.
    pub fn count_down(&self) -> bool {
        finish(&self.0)
    }

    pub async fn wait(&self) {
        Completion {
            shared: &self.0,
            ticket: None,
        }
        .await
    }
}

/// A counter that releases all waiters when it reaches zero and then stays
/// open. Clones share the counter.
#[derive(Clone)]
pub struct CountdownLatch(Arc<InlineLatch>);
impl CountdownLatch {
    /// Create a latch. A count of zero is already open.
    pub fn new(count: usize) -> Self {
        Self(Arc::new(InlineLatch::new(count)))
    }
    /// The current count.
    pub fn remaining(&self) -> usize {
        self.0.remaining()
    }

    /// Decrease the count unless it is zero. Returns true only for the call that
    /// opened the latch.
    pub fn count_down(&self) -> bool {
        self.0.count_down()
    }
    /// Wait until the count is zero. Dropping the wait does not change the count.
    pub async fn wait(&self) {
        self.0.wait().await
    }
}

/// Tracks a changing number of work units. Clones share the count.
///
/// Create a [`WaitGuard`] for each unit before starting the work and before
/// waiting. A wait on an empty group completes immediately.
///
/// ```
/// use ritsu::{sync::WaitGroup, LocalExecutor};
///
/// let group = WaitGroup::new();
/// for _ in 0..3 {
///     let worker = group.worker();
///     std::thread::spawn(move || {
///         // Dropping the worker finishes its unit, even on panic.
///         let _worker = worker;
///     });
/// }
/// LocalExecutor::new().run_until(group.wait());
/// assert_eq!(group.remaining(), 0);
/// ```
#[derive(Clone, Default)]
pub struct WaitGroup(Shared);
impl WaitGroup {
    /// Create an empty group.
    pub fn new() -> Self {
        Self::default()
    }
    /// Number of unfinished units.
    pub fn remaining(&self) -> usize {
        self.0.lock().unwrap().remaining
    }
    /// Register one unit of work.
    ///
    /// # Panics
    /// Panics if the count would overflow.
    pub fn worker(&self) -> WaitGuard {
        let registered = add_work(&mut self.0.lock().unwrap().remaining);
        assert!(registered, "worker count exhausted");
        WaitGuard(self.0.clone())
    }
    /// Wait until no unit is left. Units that are added after that moment do not matter,
    /// even if this has not been polled since. Dropping the future changes nothing.
    pub async fn wait(&self) {
        Completion {
            shared: &self.0,
            ticket: None,
        }
        .await
    }
}

/// One unit of work of a [`WaitGroup`]. Dropping it finishes the unit, also after a
/// panic.
#[must_use]
pub struct WaitGuard(Shared);
impl WaitGuard {
    /// Finish this unit. The same as dropping the worker.
    pub fn done(self) {
        drop(self);
    }
}
impl Drop for WaitGuard {
    fn drop(&mut self) {
        finish(&self.0);
    }
}
