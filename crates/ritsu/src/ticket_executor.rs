//! Experimental, bounded, single-owner scheduler with remote byte-ticket wakes.
//! Futures may be !Send. Only the signal crosses threads.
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

struct Job {
    signal: Arc<Signal>,
    future: Pin<Box<dyn Future<Output = ()>>>,
}

#[derive(Default)]
struct Slot {
    job: Option<Job>,
    draining: bool,
}

// On completion, cancellation or unwind, retire before dropping user code.
// A wake may already own publication rights, even before its ticket arrives.
struct PollGuard<'a> {
    slot: &'a mut Slot,
    pending: bool,
}
impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        if self.pending {
            return;
        }
        if let Some(job) = self.slot.job.take() {
            self.slot.draining = job.signal.gate.retire();
        }
    }
}

/// A bounded scheduler, tied to its creating thread by its local future slots.
pub struct TicketExecutor {
    slots: [Slot; CAPACITY],
    tx: tickets::Sender,
    rx: tickets::Receiver,
}

impl Default for TicketExecutor {
    fn default() -> Self {
        let (tx, rx) = tickets::channel();
        Self {
            slots: std::array::from_fn(|_| Slot::default()),
            tx,
            rx,
        }
    }
}

impl TicketExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the original unpolled future if all slots are occupied or
    /// awaiting drain of a concurrent wake. Drive the executor before retrying.
    pub fn try_spawn<F: Future<Output = ()> + 'static>(
        &mut self,
        future: F,
    ) -> Result<AbortHandle, F> {
        let Some(id) = self
            .slots
            .iter()
            .position(|s| s.job.is_none() && !s.draining)
        else {
            return Err(future);
        };
        let signal = Arc::new(Signal {
            slot: id as u8,
            tx: self.tx.clone(),
            owner: thread::current(),
            gate: Gate::new(),
            aborted: AtomicBool::new(false),
        });
        self.slots[id].job = Some(Job {
            signal: signal.clone(),
            future: Box::pin(future),
        });
        signal.wake_by_ref();
        Ok(AbortHandle(signal))
    }

    /// Consume at most one ticket, including a retired task's final wake.
    pub fn try_tick(&mut self) -> bool {
        let Ok(id) = self.rx.try_recv() else {
            return false;
        };
        let slot = &mut self.slots[id as usize];
        if std::mem::take(&mut slot.draining) {
            return true;
        }
        let mut guard = PollGuard {
            slot,
            pending: false,
        };
        let job = guard.slot.job.as_mut().expect("ticket must have an owner");
        job.signal.gate.begin();
        if !job.signal.aborted.load(Ordering::Acquire) {
            let waker = Waker::from(job.signal.clone());
            if job
                .future
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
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
                if self.slots.iter().all(|s| s.job.is_none()) {
                    return;
                }
                thread::park();
            }
        }
    }
}

impl Drop for TicketExecutor {
    fn drop(&mut self) {
        self.tx.close();
        for job in self.slots.iter().filter_map(|slot| slot.job.as_ref()) {
            job.signal.gate.retire();
        }
    }
}
