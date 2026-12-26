//! Experimental, bounded, single-owner scheduler with remote byte-ticket wakes.
//! Local futures may be !Send. Remote embedded signals require a Send payload.
use crate::oneshot;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    thread::{self, Thread},
};
pub use tickets::CAPACITY;
use verus_memory::tickets::{self, SendError};

include!("ticket_gate.rs");
include!("ticket_owned.rs");
include!("ticket_abort.rs");
include!("ticket_words.rs");
include!("ticket_route.rs");
include!("extent_steps.rs");
include!("region_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
ticket_route!(rust_items);
owner_steps!(rust_items);
owned_steps!(rust_items);
abort_steps!(rust_items);
extent_steps!(rust_items);
region_steps!(rust_items);
const _: () = assert!(CAPACITY == 7);

pub(crate) struct Signal {
    slot: u8,
    offset: u8,
    block: Arc<Block>,
    owner: Thread,
    gate: Gate,
    aborted: AtomicBool,
}
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.notify();
    }
}
impl Signal {
    fn new(shards: &Words, shard: usize, slot: u8) -> Self {
        let (block, offset) = shards.route(shard);
        Self {
            slot,
            offset,
            block,
            owner: thread::current(),
            gate: Gate::new(),
            aborted: AtomicBool::new(false),
        }
    }
    pub(crate) fn notify(&self) {
        if !self.gate.claim() {
            return;
        }
        match self.block[self.offset as usize].try_send(self.slot) {
            Ok(()) => self.owner.unpark(),
            Err(SendError::Closed(_)) => {} // executor teardown
            Err(SendError::Full(_)) => unreachable!("one ticket per occupied slot"),
        }
    }
}

/// Dropping this handle leaves the task running.
#[derive(Clone)]
pub struct AbortHandle(Arc<Signal>);
impl AbortHandle {
    /// Request owner-side cancellation. An in-flight poll may complete.
    pub fn abort(&self) {
        request_abort(&self.0.aborted);
        self.0.wake_by_ref();
    }
}

enum Body {
    Pinned(Pin<Box<dyn Future<Output = ()>>>),
    Inline(crate::runtime::Inline),
}
impl Body {
    fn poll(&mut self, cx: &mut Context<'_>) -> std::task::Poll<()> {
        match self {
            Body::Pinned(f) => f.as_mut().poll(cx),
            Body::Inline(f) => f.poll(cx),
        }
    }
}

enum Job {
    Routed(Arc<Signal>, Body),
    Embedded(crate::runtime::Inline),
}
impl Job {
    fn signal(&self) -> &Signal {
        match self {
            Self::Routed(signal, _) => signal,
            Self::Embedded(job) => job.signal(),
        }
    }
    fn waker(&self) -> Waker {
        match self {
            Self::Routed(signal, _) => Waker::from(signal.clone()),
            Self::Embedded(job) => job.waker(),
        }
    }
    fn poll(&mut self, cx: &mut Context<'_>) -> std::task::Poll<()> {
        match self {
            Self::Routed(_, future) => future.poll(cx),
            Self::Embedded(job) => job.poll(cx),
        }
    }
}

#[derive(Default)]
struct Slot {
    job: Option<Job>,
    draining: bool,
    spare: Option<Arc<Signal>>,
}

// On completion, cancellation or unwind, retire before dropping user code.
// A wake may already own publication rights, even before its ticket arrives.
struct PollGuard<'a> {
    owner: &'a mut TicketExecutor,
    id: usize,
    pending: bool,
}
impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        let slot = &mut self.owner.slots[self.id];
        if let Some(job) = take_job(&mut slot.job, self.pending) {
            slot.draining = job.signal().gate.retire();
            finish_slot(
                self.id,
                slot.draining,
                &mut self.owner.live,
                &mut self.owner.free,
            );
            if !slot.draining {
                release_region(self.owner.shards.occupied(self.id));
            }
            if thread::panicking() {
                let _ = crate::blocking::isolated(|| drop(job));
                return;
            }
            if let Job::Routed(signal, _) = job {
                slot.spare = Some(signal);
            }
        }
    }
}

/// A bounded scheduler, tied to its creating thread by its local future slots.
/// Each shard owns up to seven slots, with FIFO order within the shard.
pub struct TicketExecutor {
    slots: Box<[Slot]>,
    shards: Words,
    cursor: usize,
    extent: usize,
    last: usize,
    free: Vec<usize>,
    live: usize,
}

impl Default for TicketExecutor {
    fn default() -> Self {
        Self::with_capacity(CAPACITY)
    }
}

impl TicketExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Preallocate exactly this many task slots. Zero rejects every spawn.
    pub fn with_capacity(capacity: usize) -> Self {
        let shards = Words::new(capacity.div_ceil(CAPACITY));
        Self {
            slots: (0..capacity).map(|_| Slot::default()).collect(),
            shards,
            cursor: 0,
            extent: 0,
            last: 0,
            free: (0..capacity).rev().collect(),
            live: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Quarantined slots remain unavailable until their stale ticket drains.
    pub fn available(&self) -> usize {
        self.free.len()
    }

    /// Return the original unpolled future if all slots are occupied or
    /// awaiting drain of a concurrent wake. Drive the executor before retrying.
    pub fn try_spawn<F: Future<Output = ()> + 'static>(
        &mut self,
        future: F,
    ) -> Result<AbortHandle, F> {
        let Some(id) = admit(&mut self.free) else {
            return Err(future);
        };
        Ok(self.install(id, Box::pin(future)))
    }

    /// Publish a typed result through a one-shot. Dropping the receiver
    /// relinquishes observation. Aborted tasks close their sender on cleanup.
    pub fn try_spawn_result<F: Future + 'static>(
        &mut self,
        future: F,
    ) -> Result<(AbortHandle, oneshot::Receiver<F::Output>), F> {
        let Some(id) = admit(&mut self.free) else {
            return Err(future);
        };
        let (tx, rx) = oneshot::channel();
        let handle = self.install(
            id,
            Box::pin(crate::executor::returning(future, move |value| {
                if let Err(abandoned) = tx.send(value) {
                    let _ = crate::blocking::isolated(|| drop(abandoned));
                }
            })),
        );
        Ok((handle, rx))
    }

    // The worker already pinned this task before admission. Only the owner
    // may install it, immediately after checking the available slot count.
    pub(crate) fn try_spawn_pinned(&mut self, future: Pin<Box<dyn Future<Output = ()>>>) -> bool {
        let Some(id) = admit(&mut self.free) else {
            return false;
        };
        self.install(id, future);
        true
    }

    fn install(&mut self, id: usize, future: Pin<Box<dyn Future<Output = ()>>>) -> AbortHandle {
        self.install_body(id, Body::Pinned(future))
    }

    pub(crate) fn try_spawn_inline(&mut self, job: crate::runtime::Inline) -> bool {
        let Some(id) = admit(&mut self.free) else {
            return false;
        };
        self.install_body(id, Body::Inline(job));
        true
    }

    pub(crate) fn try_spawn_embedded(&mut self, job: crate::runtime::Inline) -> bool {
        let Some(id) = admit(&mut self.free) else {
            return false;
        };
        debug_assert!(!self.slots[id].draining);
        let (shard, slot) = locate(id);
        self.extent = extend(self.extent, shard);
        job.bind(Signal::new(&self.shards, shard, slot));
        self.live += 1;
        claim_region(self.shards.occupied(id));
        let installed = self.slots[id].job.insert(Job::Embedded(job));
        installed.signal().notify();
        true
    }

    fn install_body(&mut self, id: usize, future: Body) -> AbortHandle {
        debug_assert!(!self.slots[id].draining);
        // The same physical slot always has the same route and thread.
        // A stale waker or abort handle forbids reusing its allocation.
        let (shard, slot) = locate(id);
        self.extent = extend(self.extent, shard);
        let signal = self.slots[id]
            .spare
            .take()
            .and_then(|mut previous| {
                let unique = Arc::get_mut(&mut previous)?;
                unique.gate = Gate::new();
                *unique.aborted.get_mut() = false;
                Some(previous)
            })
            .unwrap_or_else(|| Arc::new(Signal::new(&self.shards, shard, slot)));
        self.live += 1;
        claim_region(self.shards.occupied(id));
        self.slots[id].job = Some(Job::Routed(signal.clone(), future));
        signal.wake_by_ref();
        AbortHandle(signal)
    }

    fn next_ticket(&mut self) -> Option<usize> {
        // A live count of zero is insufficient here. Even the very last
        // task can leave a delayed wake with a quarantined physical slot.
        let count = scan_extent(self.extent, self.available(), self.capacity());
        if count == 1 {
            // The sole shard wraps to itself and byte equals physical id.
            let byte = self.shards.get(0).try_recv().ok()?;
            self.last = restore(0, byte);
            return Some(self.last);
        }
        if count == 0 {
            self.extent = 0;
            self.cursor = 0;
            return None;
        }
        // A drained burst may leave one active task anywhere below the
        // high-water mark. Only the owner changes occupancy. Validate
        // the hint against both live jobs and unpaid wake debt.
        if count > 8 {
            let last = &self.slots[self.last];
            if sole_slot(
                self.available(),
                self.capacity(),
                last.job.is_some(),
                last.draining,
            ) {
                let shard = locate(self.last).0;
                let byte = self.shards.get(shard).try_recv().ok()?;
                self.cursor = advance(shard, count);
                return Some(restore(shard, byte));
            }
        }
        if count > 32 && self.capacity() - self.available() < count {
            return self.scan_sparse(count);
        }
        for _ in 0..count {
            let shard = self.cursor;
            self.cursor = advance(shard, count);
            if let Ok(byte) = self.shards.get(shard).try_recv() {
                self.last = restore(shard, byte);
                return Some(self.last);
            }
        }
        None
    }

    fn scan_sparse(&mut self, count: usize) -> Option<usize> {
        let mut budget = count;
        while budget > 0 {
            let shard = self.cursor;
            if self.shards.empty_region(shard) {
                (self.cursor, budget) = skip_region(shard, count, budget);
            } else {
                self.cursor = advance(shard, count);
                if let Ok(byte) = self.shards.get(shard).try_recv() {
                    self.last = restore(shard, byte);
                    return Some(self.last);
                }
                budget -= 1;
            }
        }
        None
    }

    /// Consume at most one ticket, including a retired task's final wake.
    /// Start the next search immediately after the last successful shard.
    pub fn try_tick(&mut self) -> bool {
        let Some(id) = self.next_ticket() else {
            return false;
        };
        let slot = &mut self.slots[id];
        if discard_stale(id, &mut slot.draining, &mut self.free) {
            release_region(self.shards.occupied(id));
            return true;
        }
        let mut guard = PollGuard {
            owner: self,
            id,
            pending: false,
        };
        let job = guard.owner.slots[id]
            .job
            .as_mut()
            .expect("ticket must have an owner");
        job.signal().gate.begin();
        if can_poll(&job.signal().aborted) {
            let waker = job.waker();
            if crate::coop::scoped(|| job.poll(&mut Context::from_waker(&waker))).is_pending() {
                // The job stays in its slot until a later wake or cancellation.
                guard.pending = true;
            }
        }
        true
    }

    /// Drive all live tasks to completion or cancellation on their owner.
    /// Do not nest inside a driver relying on this thread's park token.
    pub fn run(&mut self) {
        loop {
            if !self.try_tick() {
                if self.live == 0 {
                    return;
                }
                thread::park();
            }
        }
    }
}

impl Drop for TicketExecutor {
    fn drop(&mut self) {
        self.shards.close();
        for job in self.slots.iter().filter_map(|slot| slot.job.as_ref()) {
            job.signal().gate.retire();
        }
        // A job can run arbitrary destructors and wake any other job. All
        // gates are already retired before removing the first owner.
        crate::primitives::run_batch(self.slots.iter_mut().filter_map(|s| s.job.take()), drop);
    }
}
