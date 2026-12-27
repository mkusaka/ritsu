//! Experimental, bounded, single-owner scheduler with remote byte-ticket wakes.
//! Local futures may be !Send. Remote embedded signals require a Send payload.
use crate::{marks::Marks, oneshot, runtime::sleeper::Unparker};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    thread,
};
pub use tickets::CAPACITY;
use verus_memory::tickets::{self, SendError};

include!("ticket_gate.rs");
include!("ticket_owned.rs");
include!("ticket_abort.rs");
include!("ticket_words.rs");
include!("ticket_route.rs");
include!("ticket_storage.rs");
include!("extent_steps.rs");
include!("region_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
ticket_route!(rust_items);
route_storage!(rust_items);
reset_steps!(rust_items);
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
    owner: Unparker,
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
    fn new(shards: &Words, shard: usize, slot: u8, owner: Unparker) -> Self {
        let (block, offset) = shards.route(shard);
        Self {
            slot,
            offset,
            block,
            owner,
            gate: Gate::new(),
            aborted: AtomicBool::new(false),
        }
    }
    pub(crate) fn notify(&self) {
        if !self.gate.claim() {
            return;
        }
        self.publish_claim();
    }

    // A successful claim can be delayed across the owner's retirement.
    // The owner keeps this byte quarantined until the matching pop.
    #[inline]
    fn publish_claim(&self) {
        match self.block[self.offset as usize].try_send(self.slot) {
            Ok(()) => {
                self.block.mark(self.offset);
                #[cfg(feature = "diagnostics")]
                crate::diagnostics::TICKET_POSTS.fetch_add(1, Ordering::Relaxed);
                self.owner.unpark();
            }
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

enum Job {
    Pinned(Pin<Box<dyn Future<Output = ()>>>),
    Inline(crate::runtime::Inline),
}
impl Job {
    fn signal<'a>(&'a self, routed: &'a Option<Arc<Signal>>, embedded: bool) -> &'a Signal {
        match selected_route(routed, embedded) {
            Some(signal) => signal,
            None => match self {
                Self::Inline(job) => job.signal(),
                Self::Pinned(_) => unreachable!("pinned job requires a route"),
            },
        }
    }
    fn begin(&self, routed: &Option<Arc<Signal>>, embedded: bool) -> Option<Waker> {
        if let Some(signal) = selected_route(routed, embedded) {
            signal.gate.begin();
            return can_poll(&signal.aborted).then(|| Waker::from(signal.clone()));
        }
        let Self::Inline(job) = self else {
            unreachable!("pinned job requires a route")
        };
        let signal = job.signal();
        signal.gate.begin();
        can_poll(&signal.aborted).then(|| job.waker())
    }
    fn poll(&mut self, cx: &mut Context<'_>) -> std::task::Poll<()> {
        match self {
            Self::Pinned(f) => f.as_mut().poll(cx),
            Self::Inline(f) => f.poll(cx),
        }
    }
}

#[derive(Default)]
struct Slot {
    job: Option<Job>,
    draining: bool,
    embedded: bool,
    // A separately routed job uses this allocation until retirement.
    // Between such jobs it is the spare, even while an embedded job runs.
    routed: Option<Arc<Signal>>,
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
            #[cfg(feature = "diagnostics")]
            crate::diagnostics::TICKET_RETIREMENTS.fetch_add(1, Ordering::Relaxed);
            slot.draining = job.signal(&slot.routed, slot.embedded).gate.retire();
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
                drop(unwind_route(&mut slot.routed, slot.embedded));
                let _ = crate::blocking::isolated(|| drop(job));
            }
        }
    }
}

/// A bounded scheduler, tied to its creating thread by its local future slots.
/// Each shard owns up to seven slots, with FIFO order within the shard.
pub struct TicketExecutor {
    // Grows a block at a time. Nothing outside refers to a slot by address.
    slots: Vec<Slot>,
    capacity: usize,
    shards: Words,
    owner: Unparker,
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
    /// Create an executor with seven task slots.
    pub fn new() -> Self {
        Self::default()
    }

    /// Accept up to this many tasks at once. Zero rejects every spawn. Slots
    /// are allocated when first needed and kept until the executor is dropped.
    pub fn with_capacity(capacity: usize) -> Self {
        Self::woken_by(capacity, Unparker::Thread(thread::current()))
    }

    /// A worker that sleeps in its own way. It must not call `run`.
    pub(crate) fn woken_by(capacity: usize, owner: Unparker) -> Self {
        let mut executor = Self {
            owner,
            slots: Vec::new(),
            capacity,
            shards: Words::new(capacity.div_ceil(CAPACITY)),
            cursor: 0,
            extent: 0,
            last: 0,
            free: Vec::new(),
            live: 0,
        };
        executor.grow();
        executor
    }

    // Add the slots of one block of words, lowest id first in line.
    fn grow(&mut self) {
        let from = self.slots.len();
        let to = self.capacity.min(from + 8 * CAPACITY);
        if from < to {
            self.shards.grow();
            self.slots.resize_with(to, Slot::default);
            self.free.extend((from..to).rev());
        }
    }

    fn reserve(&mut self) -> Option<usize> {
        if self.free.is_empty() {
            self.grow();
        }
        admit(&mut self.free)
    }

    /// Total number of task slots.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Quarantined slots remain unavailable until their stale ticket drains.
    pub fn available(&self) -> usize {
        self.free.len() + self.capacity - self.slots.len()
    }

    /// Return the original unpolled future if all slots are occupied or
    /// awaiting drain of a concurrent wake. Drive the executor before retrying.
    pub fn try_spawn<F: Future<Output = ()> + 'static>(
        &mut self,
        future: F,
    ) -> Result<AbortHandle, F> {
        let Some(id) = self.reserve() else {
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
        let Some(id) = self.reserve() else {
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
        let Some(id) = self.reserve() else {
            return false;
        };
        self.install(id, future);
        true
    }

    fn install(&mut self, id: usize, future: Pin<Box<dyn Future<Output = ()>>>) -> AbortHandle {
        self.install_body(id, Job::Pinned(future))
    }

    pub(crate) fn try_spawn_inline(&mut self, job: crate::runtime::Inline) -> bool {
        let Some(id) = self.reserve() else {
            return false;
        };
        self.install_body(id, Job::Inline(job));
        true
    }

    pub(crate) fn try_spawn_embedded(&mut self, job: crate::runtime::Inline) -> bool {
        let Some(id) = self.reserve() else {
            return false;
        };
        debug_assert!(!self.slots[id].draining);
        let (shard, slot) = locate(id);
        self.extent = extend(self.extent, shard);
        job.bind(Signal::new(&self.shards, shard, slot, self.owner.clone()));
        self.live += 1;
        claim_region(self.shards.occupied(id));
        let slot = &mut self.slots[id];
        slot.embedded = install_route(&mut slot.routed, None);
        let installed = slot.job.insert(Job::Inline(job));
        installed.signal(&slot.routed, slot.embedded).notify();
        true
    }

    // Cache a strong reference before publishing the first wake. The
    // private worker immediately drops its temporary abort handle.
    fn install_body(&mut self, id: usize, future: Job) -> AbortHandle {
        debug_assert!(!self.slots[id].draining);
        // The same physical slot always has the same route and thread.
        // A stale waker or abort handle forbids reusing its allocation.
        let (shard, slot) = locate(id);
        self.extent = extend(self.extent, shard);
        let signal = self.slots[id]
            .routed
            .take()
            .and_then(|mut previous| {
                let unique = Arc::get_mut(&mut previous)?;
                #[cfg(feature = "diagnostics")]
                crate::diagnostics::SIGNAL_REUSES.fetch_add(1, Ordering::Relaxed);
                reset_route(&mut unique.gate, unique.aborted.get_mut(), Gate::new());
                Some(previous)
            })
            .unwrap_or_else(|| {
                let owner = self.owner.clone();
                Arc::new(Signal::new(&self.shards, shard, slot, owner))
            });
        self.live += 1;
        claim_region(self.shards.occupied(id));
        let slot = &mut self.slots[id];
        slot.embedded = install_route(&mut slot.routed, Some(signal.clone()));
        slot.job = Some(future);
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
        // Go straight to the next word holding a ticket. The searches below
        // then succeed at their first word.
        self.cursor = self.shards.posted(self.cursor)?;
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
        if sparse_scan(count, self.capacity(), self.available()) {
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
        let slot = &mut guard.owner.slots[id];
        let job = slot.job.as_mut().expect("ticket must have an owner");
        if let Some(waker) = job.begin(&slot.routed, slot.embedded) {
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
        for slot in &self.slots {
            if let Some(job) = &slot.job {
                job.signal(&slot.routed, slot.embedded).gate.retire();
            }
        }
        // A job can run arbitrary destructors and wake any other job. All
        // gates are already retired before removing the first owner.
        crate::primitives::run_batch(self.slots.iter_mut().filter_map(|s| s.job.take()), drop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn paused_publication_survives_foreign_admission_and_sparse_drain() {
        use std::{future::poll_fn, sync::mpsc, task::Poll};

        const N: usize = 233;
        let mut owner = TicketExecutor::with_capacity(N);
        let (start, poll) = mpsc::channel();
        let (held, claimed) = mpsc::channel();
        let (resume, retired) = mpsc::channel();
        let handle = owner
            .try_spawn(async move {
                start.send(()).unwrap();
                claimed.recv().unwrap();
            })
            .ok()
            .unwrap();
        let old = handle.0.clone();
        let publisher = thread::spawn(move || {
            poll.recv().unwrap();
            assert!(old.gate.claim());
            held.send(()).unwrap();
            retired.recv().unwrap();
            old.publish_claim();
        });
        assert!(owner.try_tick());
        assert!(!owner.try_tick());
        assert!(owner.slots[0].draining);
        for round in 0..2 {
            for i in 1..N {
                assert!(owner
                    .try_spawn(poll_fn(move |cx| {
                        if (i + round) % 3 == 0 {
                            cx.waker().wake_by_ref();
                        }
                        Poll::Ready(())
                    }))
                    .is_ok());
            }
            assert_eq!(owner.available(), 0);
            while owner.try_tick() {}
            assert_eq!(owner.available(), N - 1);
            assert_eq!(owner.live, 0);
            assert!(owner.slots[0].draining);
            assert_ne!(owner.last, 0);
        }
        resume.send(()).unwrap();
        publisher.join().unwrap();
        assert!(owner.try_tick());
        assert_eq!(owner.available(), N);
        assert_eq!(owner.free.last(), Some(&0));
        let next = owner.try_spawn(std::future::pending()).ok().unwrap();
        assert!(owner.try_tick());
        handle.abort();
        assert!(!owner.try_tick());
        next.abort();
        assert!(owner.try_tick());
        assert_eq!(owner.available(), N);
    }

    #[test]
    fn late_tail_returns_after_six_stale_predecessors_in_each_generation() {
        use std::{future::poll_fn, task::Poll};

        let mut owner = TicketExecutor::new();
        let mut previous = Vec::<AbortHandle>::new();
        for _ in 0..3 {
            let order: Vec<_> = owner.free.iter().rev().copied().collect();
            let mut current = Vec::new();
            for _ in 1..CAPACITY {
                current.push(
                    owner
                        .try_spawn(poll_fn(|cx| {
                            cx.waker().wake_by_ref();
                            Poll::Ready(())
                        }))
                        .ok()
                        .unwrap(),
                );
            }
            let claim = Rc::new(Cell::new(None::<AbortHandle>));
            let route = claim.clone();
            let last = owner
                .try_spawn(async move {
                    assert!(route.take().unwrap().0.gate.claim());
                })
                .ok()
                .unwrap();
            claim.set(Some(last.clone()));
            for _ in 0..CAPACITY {
                assert!(owner.try_tick());
            }
            assert_eq!(owner.live, 0);
            assert!(owner.free.is_empty());
            last.0.publish_claim();
            current.push(last);
            for n in 1..=CAPACITY {
                for old in &previous {
                    old.abort();
                }
                assert!(owner.try_tick());
                assert_eq!(owner.free, order[..n]);
            }
            assert!(!owner.try_tick());
            previous = current;
        }
    }

    #[test]
    fn cancel_recurrent_tail_behind_six_hot_predecessors_across_three_words() {
        use std::{future::poll_fn, task::Poll};

        const N: usize = 3 * CAPACITY;
        const TURNS: usize = 8;
        for abort_first in [true, false] {
            let mut owner = TicketExecutor::with_capacity(N);
            let turns = Rc::new([const { Cell::new(0usize) }; N]);
            let cancel = Rc::new(Cell::new(None::<AbortHandle>));
            let mut jobs = Vec::new();
            for id in 0..N {
                let counted = turns.clone();
                let request = cancel.clone();
                jobs.push(
                    owner
                        .try_spawn(poll_fn(move |cx| {
                            let n = counted[id].get() + 1;
                            counted[id].set(n);
                            if id == N - 1 && n == TURNS {
                                if !abort_first {
                                    cx.waker().wake_by_ref();
                                }
                                let handle = request.take().unwrap();
                                thread::spawn(move || handle.abort()).join().unwrap();
                            }
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        }))
                        .ok()
                        .unwrap(),
                );
            }
            cancel.set(Some(jobs[N - 1].clone()));
            for n in 1..=TURNS {
                for _ in 0..N {
                    assert!(owner.try_tick());
                }
                assert!(turns.iter().all(|v| v.get() == n));
            }
            for _ in 0..N {
                assert!(owner.try_tick());
            }
            assert_eq!(turns[N - 1].get(), TURNS);
            assert!(turns[..N - 1].iter().all(|v| v.get() == TURNS + 1));
            assert_eq!(owner.free, [N - 1]);
            for job in jobs {
                job.abort();
            }
            for _ in 1..N {
                assert!(owner.try_tick());
            }
            assert_eq!(owner.available(), N);
            assert!(!owner.try_tick());
            assert_eq!(Rc::strong_count(&turns), 1);
        }
    }

    #[test]
    fn only_public_install_exports_an_abort_handle() {
        let mut executor = TicketExecutor::with_capacity(1);
        let id = 0;
        assert!(executor.try_spawn_pinned(Box::pin(async {})));
        let cached = executor.slots[id].routed.as_ref().unwrap();
        let ptr = Arc::as_ptr(cached);
        assert_eq!(Arc::strong_count(cached), 1);
        assert!(executor.try_tick());
        let public = executor.try_spawn(async {}).ok().unwrap();
        assert_eq!(ptr, Arc::as_ptr(&public.0));
        assert_eq!(Arc::strong_count(&public.0), 2);
        public.abort();
        assert!(executor.try_tick());
        assert_eq!(executor.available(), 1);
    }

    #[test]
    fn exclusive_signal_resets_but_an_escaped_abort_allocates_a_fresh_route() {
        let mut executor = TicketExecutor::with_capacity(1);
        let first = executor
            .try_spawn(async { panic!("aborted job was polled") })
            .ok()
            .unwrap();
        let address = Arc::as_ptr(&first.0);
        first.abort();
        assert!(executor.try_tick());
        first.abort();
        drop(first);
        let polls = Rc::new(Cell::new(0));
        let counted = polls.clone();
        let second = executor
            .try_spawn(async move { counted.set(counted.get() + 1) })
            .ok()
            .unwrap();
        assert_eq!(address, Arc::as_ptr(&second.0));
        assert!(executor.try_tick());
        assert_eq!(polls.get(), 1);

        let counted = polls.clone();
        let third = executor
            .try_spawn(async move { counted.set(counted.get() + 1) })
            .ok()
            .unwrap();
        assert!(!Arc::ptr_eq(&second.0, &third.0));
        second.abort();
        assert!(executor.try_tick());
        assert_eq!(polls.get(), 2);
        assert!(!executor.try_tick());
        assert_eq!(executor.available(), 1);
    }
}
