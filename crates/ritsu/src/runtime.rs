//! Fixed-owner workers with bounded admission and cooperative shutdown.

use crate::LocalExecutor;
mod join_error;
mod reply;
mod spawn_error;
mod vacancy;
pub use join_error::JoinError;
use join_error::Payload;
pub use reply::AbortHandle;
use reply::Observer;
pub use spawn_error::{SpawnError, SpawnErrorKind};
use vacancy::{Ticket, Vacancy};
/// A cross-thread join handle. Dropping it withdraws observation and requests cancellation.
///
/// Use [`detach`](RemoteTask::detach) to leave the task running instead.
///
/// Awaiting it returns the value or a [`JoinError`]. A panic in the task
/// never reaches the awaiting thread unless the caller resumes it.
pub type RemoteTask<T> = reply::Handle<T, Waker>;
use crate::blocking::{caught, isolated};
use std::collections::VecDeque;
use std::future::{poll_fn, Future};
use std::io;
use std::pin::Pin;
use std::sync::atomic::{fence, AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::thread::{self, JoinHandle};
use verus_async::remote::{release_live, transfer_live};
use verus_memory::AdmissionDeque;

trait Job: Future<Output = ()> + Send {
    fn reservation(&mut self) -> &mut Reservation;
}

#[cfg(target_has_atomic = "64")]
pub(crate) use reply::Inline;
enum Submission {
    Separate(Box<dyn Job>),
    #[cfg(target_has_atomic = "64")]
    Inline(Inline),
}
impl Submission {
    fn reservation(&mut self) -> &mut Reservation {
        match self {
            Self::Separate(job) => job.reservation(),
            #[cfg(target_has_atomic = "64")]
            Self::Inline(job) => job.reservation(),
        }
    }
}
struct Entry {
    job: Submission,
    movable: bool,
}

#[derive(Default)]
struct Inbox {
    queue: AdmissionDeque<Entry>,
    movable: usize,
    waiter: Option<Waker>,
    // Includes published returns until the next admission or capacity scan.
    live: usize,
    closed: bool,
}

include!("runtime/return_steps.rs");
macro_rules! runtime_items { ($($i:item)*) => { $($i)* }; }
return_steps!(runtime_items);
include!("runtime/returns.rs");
include!("runtime/cleanup_steps.rs");
cleanup_steps!(runtime_items);

// Pin::set installs None even when dropping the old value unwinds. This
// prevents the subsequent field drop from attempting a second destruction.
fn destroy<F>(mut payload: Pin<&mut Option<F>>) -> Result<(), Payload> {
    caught(|| payload.set(None))
}

// Panics caught while finishing one task. The first is reported. A later
// one, from destroying a future whose poll already panicked, is kept for
// disposal after publication.
#[derive(Default)]
struct Panics {
    caught: bool,
    reported: Option<Payload>,
    later: Option<Payload>,
}
impl Panics {
    // Return whether an earlier panic already explains the result.
    fn record(&mut self, payload: Payload) -> bool {
        if std::mem::replace(&mut self.caught, true) {
            self.later = Some(payload);
            return true;
        }
        self.reported = Some(payload);
        false
    }

    // A destructor failure replaces a value or a cancellation.
    fn keeps_result(&mut self, destroyed: Result<(), Payload>) -> bool {
        match destroyed {
            Ok(()) => true,
            Err(payload) => self.record(payload),
        }
    }

    // Take the pending panic, if any. Each payload is reported once.
    fn reason(&mut self) -> JoinError {
        self.reported
            .take()
            .map_or_else(JoinError::cancelled, JoinError::panic)
    }
}

fn discard<T>(value: T) {
    let _ = isolated(|| drop(value));
}

#[derive(Default)]
struct SharedInbox {
    returns: Returns,
    data: Mutex<Inbox>,
    vacancy: Arc<Vacancy>,
}
impl SharedInbox {
    fn lock(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, Inbox>> {
        self.data.lock()
    }
}

type Shard = Arc<SharedInbox>;

// A reservation covers the inbox, run queue, and waiting or running future.
struct Reservation(Weak<SharedInbox>);

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(shard) = self.0.upgrade() {
            if shard.returns.publish() {
                let waiter = shard.lock().unwrap().waiter.take();
                if let Some(waker) = waiter {
                    waker.wake();
                }
            }
            shard.vacancy.released();
        }
    }
}

// Keep this order: even when the executor shuts down before the first poll,
// destroy the payload and release capacity before closing the result channel.
pin_project_lite::pin_project! {
struct Submitted<F: Future,O:Observer> {
    #[pin]
    payload: Option<F>,
    reservation: Option<Reservation>,
    result: reply::Completion<F::Output,O>,
}

impl<F: Future, O: Observer> PinnedDrop for Submitted<F, O> {
    fn drop(mut this: Pin<&mut Self>) {
        if this.as_mut().project().payload.is_some() {
            this.settle(Panics::default(), None);
        }
    }
}
}
impl<F: Future, O: Observer> Submitted<F, O> {
    fn settle(self: Pin<&mut Self>, mut panics: Panics, value: Option<F::Output>) {
        let this = self.project();
        let outcome = value.ok_or_else(|| panics.reason());
        let clean = panics.keeps_result(destroy(this.payload));
        drop(this.reservation.take());
        let (result, rejected) = after_cleanup(outcome, Err(panics.reason()), clean);
        this.result.resolve(result);
        discard(rejected);
        discard(panics);
    }
}
impl<F: Future + Send, O: Observer> Job for Submitted<F, O>
where
    F::Output: Send,
{
    fn reservation(&mut self) -> &mut Reservation {
        self.reservation.as_mut().unwrap()
    }
}

impl<F: Future, O: Observer> Future for Submitted<F, O> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut this = self.as_mut().project();
        if !this.result.begin(cx) {
            return Poll::Ready(());
        }
        let future = this.payload.as_mut().as_pin_mut().unwrap();
        let mut panics = Panics::default();
        let value = match caught(|| future.poll(cx)) {
            Ok(Poll::Pending) => return Poll::Pending,
            Ok(Poll::Ready(value)) => Some(value),
            Err(payload) => {
                panics.record(payload);
                None
            }
        };
        self.settle(panics, value);
        Poll::Ready(())
    }
}

// Discovery hints only. The two inbox locks still authorize each transfer.
// Publish before checking idle, register before checking work. SeqCst keeps
// the two checks from both missing the opposing publication.
const WORD: usize = usize::BITS as usize;
struct Bits(Box<[AtomicUsize]>);
impl Bits {
    fn new(n: usize) -> Self {
        // With only one possible peer, direct notification and scanning
        // are cheaper than maintaining discovery hints.
        if n == 2 {
            return Self(Box::default());
        }
        Self((0..n.div_ceil(WORD)).map(|_| AtomicUsize::new(0)).collect())
    }

    fn set(&self, id: usize) {
        if self.0.is_empty() {
            return;
        }
        self.0[id / WORD].fetch_or(1 << (id % WORD), Ordering::SeqCst);
        // Use an explicit store-to-load barrier in both paths so Loom
        // (which weakens SeqCst accesses) checks the same handshake.
        fence(Ordering::SeqCst);
    }

    fn clear(&self, id: usize) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let bit = 1 << (id % WORD);
        self.0[id / WORD].fetch_and(!bit, Ordering::SeqCst) & bit != 0
    }

    // Snapshot one word at a time. A failed claim can only discard a stale
    // hint. The worker accepting the notification always scans for itself.
    fn peers(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        let first = id / WORD;
        let candidates = (0..self.0.len()).flat_map(move |offset| {
            let index = (first + offset) % self.0.len();
            let mut bits = self.0[index].load(Ordering::SeqCst);
            if first == index {
                bits &= !(1 << (id % WORD));
            }
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let peer = index * WORD + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                Some(peer)
            })
        });
        self.0
            .is_empty()
            .then_some(id ^ 1)
            .into_iter()
            .chain(candidates)
    }
}

struct Directory {
    work: Bits,
    idle: Bits,
}

/// A shareable submission endpoint. It does not keep worker threads alive.
#[derive(Clone)]
pub struct Spawner {
    shards: Arc<[Shard]>,
    cursor: Arc<AtomicUsize>,
    #[cfg(target_has_atomic = "64")]
    inline: bool,
    #[cfg(target_has_atomic = "64")]
    atomic: Option<Arc<[atomic_pool::Inbox]>>,
    capacity: usize,
    vacancy: Arc<Vacancy>,
    directory: Option<Arc<Directory>>,
}

impl Spawner {
    fn worker_count(&self) -> usize {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.atomic {
            return pool.len();
        }
        self.shards.len()
    }
    fn allows_stealing(&self) -> bool {
        #[cfg(target_has_atomic = "64")]
        if self.atomic.is_some() {
            return true;
        }
        self.directory.is_some()
    }

    /// Try each worker once, starting at a rotating index.
    ///
    /// Never waits for a free slot. A rejected future is returned in the error.
    pub fn spawn<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawn_observed(future)
    }

    fn spawn_observed<F, O: Observer>(
        &self,
        future: F,
    ) -> Result<reply::Handle<F::Output, O>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let workers = self.worker_count();
        let start = self.cursor.fetch_add(1, Ordering::Relaxed) % workers;
        self.submit(
            (start..workers).chain(0..start),
            future,
            self.allows_stealing(),
        )
    }

    /// Wait for capacity on any worker, then submit as [`Self::spawn`] does.
    ///
    /// Returns the future in the error if the runtime closes first. That is
    /// the only error.
    ///
    /// # Fairness
    /// The first attempt does not queue behind earlier waiters. After that,
    /// waiters are woken in the order they arrived and one per released slot.
    /// A failed attempt keeps its place. A wakeup does not reserve the slot,
    /// so any other submission can take it first. There is no bound on the
    /// wait while others keep submitting.
    ///
    /// # Cancellation
    /// Dropping the wait before it completes drops the future without polling
    /// it, and passes on any wakeup it received. Nothing was submitted. A
    /// waiter that was woken but is neither polled nor dropped can delay the
    /// waiters behind it.
    ///
    /// # Deadlock
    /// A task keeps its slot while it waits here. If every running task waits
    /// for capacity, none of them can release any.
    pub async fn spawn_wait<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawn_observed_wait(future).await
    }

    async fn spawn_observed_wait<F, O: Observer>(
        &self,
        future: F,
    ) -> Result<reply::Handle<F::Output, O>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        crate::coop::checkpoint().await;
        let mut future = match self.spawn_observed(future) {
            Err(error) if error.is_full() => Some(error.into_inner()),
            done => return done,
        };
        let mut ticket = Ticket::new(self.vacancy.clone());
        poll_fn(|cx| {
            ticket.register(cx.waker().clone());
            let next = future.take().expect("polled after completion");
            match self.spawn_observed(next) {
                Err(error) if error.is_full() => {
                    future = Some(error.into_inner());
                    Poll::Pending
                }
                done => Poll::Ready(done),
            }
        })
        .await
    }

    /// Assign the task exclusively to a zero-based worker index.
    ///
    /// Never waits for a free slot. A rejected future is returned in the error.
    pub fn spawn_on<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        if worker >= self.worker_count() {
            return Err(SpawnError::new(SpawnErrorKind::InvalidWorker, future));
        }
        self.submit(std::iter::once(worker), future, false)
    }

    /// Admit only at this index. Other workers may claim the job before it
    /// starts if work stealing is enabled. A rejected future is returned in
    /// the error.
    pub fn spawn_preferred<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        if worker >= self.worker_count() {
            return Err(SpawnError::new(SpawnErrorKind::InvalidWorker, future));
        }
        self.submit(std::iter::once(worker), future, self.allows_stealing())
    }

    fn submit<F, O: Observer>(
        &self,
        targets: impl Iterator<Item = usize>,
        future: F,
        movable: bool,
    ) -> Result<reply::Handle<F::Output, O>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.atomic {
            return atomic_pool::submit(pool, targets, future, movable);
        }
        let mut kind = SpawnErrorKind::Closed;
        for id in targets {
            let shard = &self.shards[id];
            let mut inbox = shard.lock().unwrap();
            if inbox.closed {
                continue;
            }
            shard.returns.drain(&mut inbox.live);
            if inbox.live == self.capacity {
                kind = SpawnErrorKind::Full;
                continue;
            }
            let reservation = Reservation(Arc::downgrade(shard));
            let separate = |future, reservation| {
                let (result, join) = reply::pair();
                (
                    Submission::Separate(Box::new(Submitted {
                        payload: Some(future),
                        reservation: Some(reservation),
                        result,
                    })),
                    join,
                )
            };
            #[cfg(target_has_atomic = "64")]
            let (job, join) = if self.inline {
                let (job, join) = Inline::new(future, reservation);
                (Submission::Inline(job), join)
            } else {
                separate(future, reservation)
            };
            #[cfg(not(target_has_atomic = "64"))]
            let (job, join) = separate(future, reservation);
            admit_live(&mut inbox.live);
            inbox.queue.push_back(Entry { movable, job }, movable);
            if let Some(dir) = &self.directory {
                if movable {
                    inbox.movable += 1;
                    if inbox.movable == 1 {
                        dir.work.set(id);
                    }
                }
                if inbox.queue.len() == 1 {
                    dir.idle.clear(id);
                }
            }
            let waiter = inbox.waiter.take();
            drop(inbox);
            if let Some(waker) = waiter {
                waker.wake();
            }
            if movable {
                let dir = self.directory.as_ref().unwrap();
                for peer in dir.idle.peers(id) {
                    if dir.idle.clear(peer) {
                        let waiter = self.shards[peer].lock().unwrap().waiter.take();
                        if let Some(waker) = waiter {
                            waker.wake();
                            break;
                        }
                    }
                }
            }
            return Ok(join);
        }
        Err(SpawnError::new(kind, future))
    }
}

fn close(shard: &Shard) {
    let waiter = {
        let mut inbox = shard.lock().unwrap();
        inbox.closed = true;
        inbox.waiter.take()
    };
    if let Some(waker) = waiter {
        waker.wake();
    }
}

struct Owner(Shard, usize, Option<Arc<Directory>>);

impl Drop for Owner {
    fn drop(&mut self) {
        close(&self.0);
        self.0.vacancy.closed();
        if let Some(dir) = &self.2 {
            dir.work.clear(self.1);
            dir.idle.clear(self.1);
        }
        let discarded = std::mem::take(&mut self.0.lock().unwrap().queue);
        drop(discarded);
    }
}

impl Spawner {
    fn steal(&self, id: usize) -> Option<Entry> {
        let local = &self.shards[id];
        let dir = self.directory.as_ref()?;
        for victim in dir.work.peers(id) {
            let remote = &self.shards[victim];
            // Lock both inboxes in index order. Transfer the reservation
            // atomically with removing the job, before any local polling.
            let (mut dst, mut src) = if id < victim {
                (local.lock().unwrap(), remote.lock().unwrap())
            } else {
                let src = remote.lock().unwrap();
                (local.lock().unwrap(), src)
            };
            local.returns.drain(&mut dst.live);
            if dst.closed || dst.live == self.capacity || !dst.queue.is_empty() {
                break;
            }
            if !src.closed && src.movable > 0 {
                if let Some(mut entry) = src.queue.steal() {
                    entry.job.reservation().0 = Arc::downgrade(local);
                    src.movable -= 1;
                    if src.movable == 0 {
                        dir.work.clear(victim);
                    }
                    dir.idle.clear(id);
                    transfer_live(&mut src.live, &mut dst.live);
                    drop((src, dst));
                    // Total capacity is unchanged, but a waiter scanning both
                    // inboxes could have found each full at the wrong moment.
                    local.vacancy.released();
                    return Some(entry);
                }
            }
        }
        None
    }
}

#[cfg(target_has_atomic = "64")]
mod atomic_pool;
#[cfg(target_has_atomic = "64")]
mod ticket_pool;

enum Dispatch {
    Stop,
    Wait,
    Admit(Entry, bool),
}

// Both backends use the same admission and reservation transfer. A ticket
// worker may temporarily lack a physical slot while retired wakes drain.
fn dispatch(
    owner: &Owner,
    id: usize,
    pool: Option<&Spawner>,
    waiter: &Waker,
    available: bool,
) -> Dispatch {
    let mut inbox = owner.0.lock().unwrap();
    if inbox.closed {
        return Dispatch::Stop;
    }
    inbox.waiter.get_or_insert_with(|| waiter.clone());
    if !available {
        return Dispatch::Wait;
    }
    let job = inbox.queue.pop_front();
    let more = !inbox.queue.is_empty();
    let mut scan = false;
    if let Some(pool) = pool {
        let dir = pool.directory.as_ref().unwrap();
        if job.as_ref().is_some_and(|e| e.movable) {
            inbox.movable -= 1;
            if inbox.movable == 0 {
                dir.work.clear(id);
            }
        }
        if job.is_none() && owner.0.returns.can_scan(&mut inbox.live, pool.capacity) {
            dir.idle.set(id);
            scan = true;
        }
    }
    drop(inbox);
    let job = if scan { pool.unwrap().steal(id) } else { job };
    match job {
        Some(entry) => Dispatch::Admit(entry, more || pool.is_some()),
        None => Dispatch::Wait,
    }
}

fn drive(owner: Owner, id: usize, pool: Option<Spawner>) {
    let executor = LocalExecutor::new();
    executor.run_until(poll_fn(|cx| {
        match dispatch(&owner, id, pool.as_ref(), cx.waker(), true) {
            Dispatch::Stop => return Poll::Ready(()),
            Dispatch::Wait => {}
            Dispatch::Admit(entry, rescan) => {
                let future: Pin<Box<dyn Job>> = match entry.job {
                    Submission::Separate(job) => Box::into_pin(job),
                    #[cfg(target_has_atomic = "64")]
                    Submission::Inline(_) => unreachable!("inline submissions use ticket workers"),
                };
                executor.admit(future);
                // One admission per root poll leaves one tick for local jobs.
                if rescan {
                    cx.waker().wake_by_ref();
                }
            }
        }
        Poll::Pending
    }));
}

#[derive(Clone, Copy)]
enum Backend {
    Fixed,
    Stealing,
    #[cfg(target_has_atomic = "64")]
    TicketStealing,
    #[cfg(target_has_atomic = "64")]
    Inline,
    #[cfg(target_has_atomic = "64")]
    Atomic,
    #[cfg(target_has_atomic = "64")]
    AtomicSlots,
    #[cfg(target_has_atomic = "64")]
    Embedded(usize),
}

/// A fixed set of worker threads. Started tasks stay on their owner.
pub struct Runtime {
    spawner: Spawner,
    threads: Vec<JoinHandle<()>>,
}

impl Runtime {
    /// Start workers with a positive per-worker limit on outstanding tasks.
    pub fn new(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::start(workers, capacity_per_worker, Backend::Fixed)
    }

    /// Enable stealing of unstarted jobs except those pinned by Spawner::spawn_on.
    pub fn with_work_stealing(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::start(workers, capacity_per_worker, Backend::Stealing)
    }

    /// Steal unstarted jobs, then drive each claimed job on its owner with
    /// lock-free ticket queues. Admission, steals and results still use locks.
    /// Preallocates capacity_per_worker task slots on each worker.
    #[cfg(target_has_atomic = "64")]
    pub fn with_ticket_stealing(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::start(workers, capacity_per_worker, Backend::TicketStealing)
    }

    /// Ticket workers with coallocated remote future, control and result.
    /// A join or weak abort handle may retain storage for the entire allocation.
    /// The worker still destroys the future before waking the joiner.
    #[cfg(target_has_atomic = "64")]
    pub fn with_inline_tasks(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::start(workers, capacity_per_worker, Backend::Inline)
    }

    /// Inline tasks with bounded atomic admission lanes and atomic steals.
    /// The owner takes the oldest job per lane and rotates across lanes.
    /// In-flight reservations, including attempted steals, count toward capacity.
    #[cfg(target_has_atomic = "64")]
    pub fn with_atomic_stealing(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::start(workers, capacity_per_worker, Backend::Atomic)
    }

    /// As with_atomic_stealing, with an inline SC transfer cell per
    /// admission seat. Result and private future access still use locks.
    #[cfg(target_has_atomic = "64")]
    pub fn with_atomic_slots(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::start(workers, capacity_per_worker, Backend::AtomicSlots)
    }

    /// Atomic slots with one allocation for the remote task, join state
    /// and wake route. Escaped wakers retain the entire empty task storage
    /// after retirement. Prefer separate signals for large futures whose
    /// wakers may outlive their joins.
    #[cfg(target_has_atomic = "64")]
    pub fn with_embedded_wakes(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::with_bounded_wakes(workers, capacity_per_worker, usize::MAX)
    }

    /// Use embedded wakes when the combined task storage (including
    /// result, control and signal, excluding Arc header and heap data)
    /// fits the given size. Larger tasks use a separate wake signal.
    /// Zero disables embedding. The limit applies to each task individually.
    #[cfg(target_has_atomic = "64")]
    pub fn with_bounded_wakes(
        workers: usize,
        capacity_per_worker: usize,
        max_task_bytes: usize,
    ) -> io::Result<Self> {
        Self::start(
            workers,
            capacity_per_worker,
            Backend::Embedded(max_task_bytes),
        )
    }

    fn start(workers: usize, capacity_per_worker: usize, backend: Backend) -> io::Result<Self> {
        let stealing = !matches!(backend, Backend::Fixed);
        if workers == 0 || capacity_per_worker == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero workers or capacity",
            ));
        }
        // Atomic workers own their own admission table. Do not also
        // allocate a legacy mutex inbox and discovery bitmap per worker.
        let legacy = match backend {
            #[cfg(target_has_atomic = "64")]
            Backend::Atomic | Backend::AtomicSlots | Backend::Embedded(_) => 0,
            _ => workers,
        };
        let vacancy = Arc::<Vacancy>::default();
        let mut runtime = Self {
            spawner: Spawner {
                shards: (0..legacy)
                    .map(|_| {
                        Arc::new(SharedInbox {
                            vacancy: vacancy.clone(),
                            ..SharedInbox::default()
                        })
                    })
                    .collect(),
                cursor: Arc::default(),
                #[cfg(target_has_atomic = "64")]
                inline: matches!(backend, Backend::Inline),
                #[cfg(target_has_atomic = "64")]
                atomic: matches!(
                    backend,
                    Backend::Atomic | Backend::AtomicSlots | Backend::Embedded(_)
                )
                .then(|| {
                    (0..workers)
                        .map(|_| {
                            atomic_pool::Inbox::sharing(
                                capacity_per_worker,
                                !matches!(backend, Backend::Atomic),
                                match backend {
                                    Backend::Embedded(limit) => limit,
                                    _ => 0,
                                },
                                vacancy.clone(),
                            )
                        })
                        .collect()
                }),
                capacity: capacity_per_worker,
                vacancy,
                directory: (stealing && legacy != 0).then(|| {
                    Arc::new(Directory {
                        work: Bits::new(workers),
                        idle: Bits::new(workers),
                    })
                }),
            },
            threads: Vec::with_capacity(workers),
        };
        for id in 0..workers {
            let owner = runtime
                .spawner
                .shards
                .get(id)
                .map(|shard| Owner(shard.clone(), id, runtime.spawner.directory.clone()));
            let pool = stealing.then(|| runtime.spawner.clone());
            let worker = thread::Builder::new()
                .name(format!("ritsu-{id}"))
                .spawn(move || match backend {
                    Backend::Fixed | Backend::Stealing => drive(owner.unwrap(), id, pool),
                    #[cfg(target_has_atomic = "64")]
                    Backend::Atomic | Backend::AtomicSlots | Backend::Embedded(_) => {
                        let pool = pool.unwrap();
                        atomic_pool::drive(pool.atomic.as_ref().unwrap(), id, pool.capacity);
                    }
                    #[cfg(target_has_atomic = "64")]
                    Backend::TicketStealing | Backend::Inline => {
                        ticket_pool::drive(owner.unwrap(), id, pool.unwrap())
                    }
                })?;
            #[cfg(target_has_atomic = "64")]
            if let Some(pool) = &runtime.spawner.atomic {
                pool[id].bind(worker.thread().clone());
            }
            runtime.threads.push(worker);
        }
        Ok(runtime)
    }

    /// Return a clonable submission endpoint for arbitrary threads.
    pub fn spawner(&self) -> Spawner {
        self.spawner.clone()
    }

    /// Submit a future without waiting for capacity. A rejected future is
    /// returned in the error.
    pub fn spawn<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn(future)
    }

    /// Submit a future, waiting for capacity. See [`Spawner::spawn_wait`].
    pub async fn spawn_wait<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn_wait(future).await
    }

    /// Create a collection of owned children, joined as they finish.
    pub fn join_set<T>(&self) -> JoinSet<T> {
        JoinSet::new(self.spawner())
    }

    /// Create a cancellation group of owned children with a common output type.
    pub fn group<T>(&self) -> TaskGroup<T> {
        TaskGroup {
            spawner: self.spawner(),
            children: VecDeque::new(),
        }
    }

    /// Close admission, cancel outstanding work, and join workers.
    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.spawner.atomic {
            for inbox in pool.iter() {
                inbox.close();
            }
        }
        for shard in self.spawner.shards.iter() {
            close(shard);
        }
        self.spawner.vacancy.closed();
        for worker in self.threads.drain(..) {
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}

/// A scope for owned children. Dropping the group requests cancellation.
/// Await join_all to observe child cleanup.
pub struct TaskGroup<T> {
    spawner: Spawner,
    children: VecDeque<RemoteTask<T>>,
}

impl<T: Send + 'static> TaskGroup<T> {
    /// Start a child and retain its join handle in the group. A rejected
    /// future is returned in the error and leaves the group unchanged.
    pub fn spawn<F>(&mut self, future: F) -> Result<(), SpawnError<F>>
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.children.push_back(self.spawner.spawn(future)?);
        Ok(())
    }

    /// Start a child, waiting for capacity. See [`Spawner::spawn_wait`].
    ///
    /// Dropping the wait before it completes drops the future and leaves the
    /// group unchanged. Children already in the group keep running.
    pub async fn spawn_wait<F>(&mut self, future: F) -> Result<(), SpawnError<F>>
    where
        F: Future<Output = T> + Send + 'static,
    {
        let child = self.spawner.spawn_wait(future).await?;
        self.children.push_back(child);
        Ok(())
    }

    /// Request cancellation for every child without waiting.
    pub fn abort_all(&self) {
        for child in &self.children {
            child.abort();
        }
    }

    /// Number of children whose result has not yet been collected.
    pub fn len(&self) -> usize {
        self.children.len()
    }

    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Wait for the oldest child, even when a later child has finished.
    /// Dropping this wait preserves the child and its result.
    pub async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        let child = self.children.front_mut()?;
        crate::coop::checkpoint().await;
        let result = child.wait().await;
        // No suspension between consuming the result and retiring its handle.
        drop(verus_async::completion_queue::take_ready(
            &mut self.children,
        ));
        Some(result)
    }

    /// Wait for all remaining children and return results in submission order.
    pub async fn join_all(mut self) -> Vec<Result<T, JoinError>> {
        let mut results = Vec::with_capacity(self.len());
        while let Some(result) = self.join_next().await {
            results.push(result);
        }
        results
    }
}

mod join_set;
pub use join_set::JoinSet;

#[cfg(test)]
mod tests {
    use super::{Bits, WORD};

    #[test]
    fn reservation_drop_bypasses_busy_inbox_without_armed_thief() {
        use super::{Arc, Reservation, Shard};
        let shard = Shard::default();
        let mut guard = shard.lock().unwrap();
        guard.live = 2;
        let reservation = Reservation(Arc::downgrade(&shard));
        let (send, recv) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            drop(reservation);
            let _ = send.send(());
        });
        let completed = recv.recv_timeout(std::time::Duration::from_secs(5));
        shard.returns.drain(&mut guard.live);
        let remaining = guard.live;
        drop(guard);
        worker.join().unwrap();
        completed.unwrap();
        assert_eq!(remaining, 1);
    }

    #[test]
    fn directory_wraps_across_words_and_excludes_self() {
        let hints = Bits::new(2 * WORD + 1);
        for id in [0, WORD - 1, WORD, 2 * WORD] {
            hints.set(id);
        }
        assert_eq!(
            hints.peers(WORD).collect::<Vec<_>>(),
            [2 * WORD, 0, WORD - 1]
        );
        assert!(hints.clear(2 * WORD));
        assert!(!hints.clear(2 * WORD));
        assert_eq!(hints.peers(0).collect::<Vec<_>>(), [WORD - 1, WORD]);
    }
}
