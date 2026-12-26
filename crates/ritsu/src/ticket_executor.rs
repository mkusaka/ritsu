//! Experimental, bounded, single-owner scheduler with remote byte-ticket wakes.
//! Futures may be !Send. Only the signal crosses threads.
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
include!("ticket_route.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
ticket_route!(rust_items);
owner_steps!(rust_items);
const _: () = assert!(CAPACITY == 7);

struct Signal {
    slot: u8,
    tx: tickets::Sender,
    owner: Thread,
    gate: Gate,
    aborted: AtomicBool,
}
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if !self.gate.claim() {
            return;
        }
        match self.tx.try_send(self.slot) {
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
        self.0.aborted.store(true, Ordering::Release);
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

struct Job {
    signal: Arc<Signal>,
    future: Body,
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
    slot: &'a mut Slot,
    id: usize,
    free: &'a mut Vec<usize>,
    live: &'a mut usize,
    pending: bool,
}
impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        if self.pending {
            return;
        }
        if let Some(job) = self.slot.job.take() {
            self.slot.draining = job.signal.gate.retire();
            finish_slot(self.id, self.slot.draining, self.live, self.free);
            self.slot.spare = Some(job.signal);
        }
    }
}

struct Shard {
    tx: tickets::Sender,
    rx: tickets::Receiver,
}

/// A bounded scheduler, tied to its creating thread by its local future slots.
/// Each shard owns up to seven slots, with FIFO order within the shard.
pub struct TicketExecutor {
    slots: Box<[Slot]>,
    shards: Box<[Shard]>,
    cursor: usize,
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
        let shards = (0..capacity.div_ceil(CAPACITY))
            .map(|_| {
                let (tx, rx) = tickets::channel();
                Shard { tx, rx }
            })
            .collect();
        Self {
            slots: (0..capacity).map(|_| Slot::default()).collect(),
            shards,
            cursor: 0,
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
            Box::pin(async move {
                let _ = tx.send(future.await);
            }),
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

    fn install_body(&mut self, id: usize, future: Body) -> AbortHandle {
        debug_assert!(!self.slots[id].draining);
        // The same physical slot always has the same route and thread.
        // A stale waker or abort handle forbids reusing its allocation.
        let signal = self.slots[id]
            .spare
            .take()
            .and_then(|mut previous| {
                let unique = Arc::get_mut(&mut previous)?;
                unique.gate = Gate::new();
                *unique.aborted.get_mut() = false;
                Some(previous)
            })
            .unwrap_or_else(|| {
                let (shard, slot) = locate(id);
                Arc::new(Signal {
                    slot,
                    tx: self.shards[shard].tx.clone(),
                    owner: thread::current(),
                    gate: Gate::new(),
                    aborted: AtomicBool::new(false),
                })
            });
        self.live += 1;
        self.slots[id].job = Some(Job {
            signal: signal.clone(),
            future,
        });
        signal.wake_by_ref();
        AbortHandle(signal)
    }

    fn next_ticket(&mut self) -> Option<usize> {
        let count = self.shards.len();
        for _ in 0..count {
            let shard = self.cursor;
            self.cursor = advance(shard, count);
            if let Ok(byte) = self.shards[shard].rx.try_recv() {
                return Some(restore(shard, byte));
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
            return true;
        }
        let mut guard = PollGuard {
            slot,
            id,
            free: &mut self.free,
            live: &mut self.live,
            pending: false,
        };
        let job = guard.slot.job.as_mut().expect("ticket must have an owner");
        job.signal.gate.begin();
        if !job.signal.aborted.load(Ordering::Acquire) {
            let waker = Waker::from(job.signal.clone());
            if crate::coop::scoped(|| job.future.poll(&mut Context::from_waker(&waker)))
                .is_pending()
            {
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
        for shard in &self.shards {
            shard.tx.close();
        }
        for job in self.slots.iter().filter_map(|slot| slot.job.as_ref()) {
            job.signal.gate.retire();
        }
    }
}
