use crate::primitives::{wake_batch, RegisteredTickets, Ticket};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

include!("group_steps.rs");
macro_rules! run {
    ($($item:item)*) => { $($item)* };
}
group_steps!(run);

/// Reusable FIFO registration barrier. Dropping a pending participant
/// withdraws it from the current round. A target of zero acts like one.
pub struct Barrier {
    target: usize,
    queue: Mutex<RegisteredTickets>,
}
#[derive(Debug)]
pub struct BarrierWaitResult(bool);
impl BarrierWaitResult {
    pub fn is_leader(&self) -> bool {
        self.0
    }
}

impl Barrier {
    pub fn new(target: usize) -> Self {
        Self {
            target: target.max(1),
            queue: Mutex::new(RegisteredTickets::default()),
        }
    }

    /// The last arrival is leader. Earlier participants remain ready
    /// even if another round starts before their next poll.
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
        drop(old);
        if ready {
            Poll::Ready(BarrierWaitResult(false))
        } else {
            Poll::Pending
        }
    }
}
impl Drop for Arrival<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.ticket {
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
        drop(old);
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
impl Drop for Completion<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.ticket {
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

/// A fixed countdown. Once open, this latch stays open.
#[derive(Clone)]
pub struct CountdownLatch(Arc<InlineLatch>);
impl CountdownLatch {
    pub fn new(count: usize) -> Self {
        Self(Arc::new(InlineLatch::new(count)))
    }
    pub fn remaining(&self) -> usize {
        self.0.remaining()
    }

    /// Return true only on the transition from one to zero.
    pub fn count_down(&self) -> bool {
        self.0.count_down()
    }
    pub async fn wait(&self) {
        self.0.wait().await
    }
}

/// Dynamic work tracking. Create one worker guard per unit before
/// starting it. A dropped guard completes its unit even on cancellation.
#[derive(Clone, Default)]
pub struct WaitGroup(Shared);
impl WaitGroup {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn remaining(&self) -> usize {
        self.0.lock().unwrap().remaining
    }
    pub fn worker(&self) -> Worker {
        let registered = add_work(&mut self.0.lock().unwrap().remaining);
        assert!(registered, "worker count exhausted");
        Worker(self.0.clone())
    }
    /// Wait for the first zero observed at or after the first poll.
    /// New work after that zero belongs to the next generation.
    pub async fn wait(&self) {
        Completion {
            shared: &self.0,
            ticket: None,
        }
        .await
    }
}

/// A single completion right. Dropping this guard is equivalent to done.
#[must_use]
pub struct Worker(Shared);
impl Worker {
    pub fn done(self) {
        drop(self);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        finish(&self.0);
    }
}
