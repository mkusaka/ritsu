//! Movable and fixed admission share one bounded atomic ticket word per
//! lane. A claimed bit remains unavailable through task retirement.
use super::{Inline, RemoteTask, SpawnError};
use crate::ticket_executor::TicketExecutor;
use std::{
    future::Future,
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::{self, Thread},
};
use verus_memory::IndexQueue;

include!("seat.rs");
include!("handoff_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
handoff_steps!(items);

struct Lane {
    ready: IndexQueue,
    free: Arc<AtomicU8>,
    slots: Box<[Mutex<Option<Inline>>]>,
}
impl Lane {
    fn new(capacity: usize) -> Self {
        Self {
            ready: IndexQueue::new(),
            free: Arc::new(AtomicU8::new((1 << capacity) - 1)),
            slots: (0..capacity).map(|_| Mutex::new(None)).collect(),
        }
    }
    // The writing producer owns the slot until publication. Successful
    // pop, steal or failed publication transfers it to exactly one taker.
    // Mutex supplies safe interior mutability. No operation waits for it.
    fn take(&self, id: u8) -> Inline {
        take_slot(
            &mut self.slots[id as usize]
                .try_lock()
                .expect("exclusive ticket"),
        )
    }
    fn publish(&self, id: u8, task: Inline, movable: bool) -> Result<(), SpawnError> {
        {
            let mut slot = self.slots[id as usize].try_lock().expect("exclusive lease");
            stage_slot(&mut slot, task);
        }
        let published = if movable {
            self.ready.try_push(id)
        } else {
            self.ready.try_push_local(id)
        };
        if published.is_err() {
            // A free bit implies room in the queue. Closure can race
            // publication, in which case this producer still owns cleanup.
            debug_assert!(self.ready.is_closed());
            drop(self.take(id));
            return Err(SpawnError::Closed);
        }
        Ok(())
    }
}

pub(super) struct Inbox {
    lanes: Box<[Lane]>,
    owner: OnceLock<Thread>,
    hint: AtomicUsize,
}
impl Inbox {
    pub(super) fn new(capacity: usize) -> Self {
        const N: usize = IndexQueue::CAPACITY;
        Self {
            lanes: (0..capacity)
                .step_by(N)
                .map(|base| Lane::new((capacity - base).min(N)))
                .collect(),
            owner: OnceLock::new(),
            hint: AtomicUsize::new(0),
        }
    }
    pub(super) fn bind(&self, thread: Thread) {
        self.owner.set(thread).expect("one owner per inbox");
    }
    fn signal(&self) {
        if let Some(owner) = self.owner.get() {
            owner.unpark();
        }
    }
    pub(super) fn close(&self) {
        for lane in &self.lanes {
            lane.ready.close();
        }
        self.signal();
    }
    fn claim(&self) -> Option<(&Lane, Lease)> {
        // A hint can race with any claim or release. Always wrap the full
        // scan before reporting saturation, including the last short lane.
        let start = self.hint.load(Ordering::Relaxed);
        for i in (start..self.lanes.len()).chain(0..start) {
            let lane = &self.lanes[i];
            if let Some(lease) = Lease::claim(&lane.free) {
                if i != start {
                    self.hint.store(i, Ordering::Relaxed);
                }
                return Some((lane, lease));
            }
        }
        None
    }
    fn closed(&self) -> bool {
        self.lanes[0].ready.is_closed()
    }
    fn pop(&self, next: &mut usize) -> Option<Inline> {
        for _ in 0..self.lanes.len() {
            let lane = &self.lanes[*next];
            *next = (*next + 1) % self.lanes.len();
            if let Some(id) = lane.ready.try_pop() {
                return Some(lane.take(id));
            }
        }
        None
    }
}

pub(super) fn submit<F: Future + Send + 'static>(
    pool: &[Inbox],
    targets: impl Iterator<Item = usize>,
    future: F,
    movable: bool,
) -> Result<RemoteTask<F::Output>, SpawnError>
where
    F::Output: Send + 'static,
{
    let mut error = SpawnError::Closed;
    for target in targets {
        let inbox = &pool[target];
        if inbox.closed() {
            continue;
        }
        let Some((lane, lease)) = inbox.claim() else {
            error = SpawnError::Full;
            continue;
        };
        let id = lease.index();
        let (task, join) = Inline::atomic(future, lease);
        lane.publish(id, task, movable)?;
        inbox.signal();
        if movable {
            for (peer, other) in pool.iter().enumerate() {
                if peer != target {
                    other.signal();
                }
            }
        }
        return Ok(join);
    }
    Err(error)
}

fn steal(pool: &[Inbox], id: usize, next: &mut usize) -> Option<Inline> {
    for _ in 0..pool.len() {
        let victim = *next;
        *next = (*next + 1) % pool.len();
        if victim == id {
            continue;
        }
        let source = &pool[victim];
        for lane in &source.lanes {
            if !lane.ready.has_movable() {
                continue;
            }
            let (_, lease) = pool[id].claim()?;
            if let Some(ticket) = lane.ready.try_steal() {
                let mut task = lane.take(ticket);
                task.transfer(lease);
                // The source might have fallen asleep at capacity while
                // we owned the stolen lease but had not returned it yet.
                source.signal();
                return Some(task);
            }
        }
    }
    None
}

struct Owner<'a>(&'a Inbox);
impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.0.close();
        while let Some(task) = self.0.pop(&mut 0) {
            drop(task);
        }
    }
}

pub(super) fn drive(pool: &[Inbox], id: usize, capacity: usize) {
    let owner = Owner(&pool[id]);
    let mut executor = TicketExecutor::with_capacity(capacity);
    let mut lane = 0;
    let mut victim = (id + 1) % pool.len();
    while !owner.0.closed() {
        if executor.available() > 0 {
            let job = owner
                .0
                .pop(&mut lane)
                .or_else(|| steal(pool, id, &mut victim));
            // Destination closure can race a successful source CAS. A
            // claimed runner already owns the new lease, so abandon it
            // here without installing it or consuming a park notification.
            let Ok(job) = accept_claim(job, owner.0.closed()) else {
                break;
            };
            if let Some(job) = job {
                assert!(executor.try_spawn_inline(job));
            }
        }
        // Poll at most one runnable per admission. Always rescan after
        // user code or stale ticket drain before relying on a park token.
        if !executor.try_tick() {
            thread::park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancelled, LocalExecutor};

    #[test]
    fn close_between_steal_and_install_returns_destination_lease() {
        let pool = [Inbox::new(1), Inbox::new(1)];
        let join = submit(
            &pool,
            [0].into_iter(),
            async { panic!("closed worker polled") },
            true,
        )
        .unwrap();
        let job = steal(&pool, 1, &mut 0);
        assert!(job.is_some());
        assert_eq!(pool[0].lanes[0].free.load(Ordering::Acquire), 1);
        assert_eq!(pool[1].lanes[0].free.load(Ordering::Acquire), 0);
        pool[1].close();
        let Err(discarded) = accept_claim(job, pool[1].closed()) else {
            panic!("admitted after close")
        };
        drop(discarded);
        assert_eq!(pool[1].lanes[0].free.load(Ordering::Acquire), 1);
        assert_eq!(LocalExecutor::new().run_until(join), Err(Cancelled));
    }
}
