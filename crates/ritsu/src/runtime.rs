//! Fixed-owner workers with bounded admission and cooperative shutdown.

use crate::{
    io::{worker::Driver, IoDriver},
    LocalExecutor,
};
mod builder;
mod context;
mod join_error;
mod reply;
mod shield;
mod shutdown;
#[cfg(target_has_atomic = "64")]
pub(crate) mod sleeper;
mod spawn_error;
mod vacancy;
pub use builder::{ExperimentalBackend, RuntimeBuilder};
pub use context::NoRuntime;
pub use join_error::JoinError;
use join_error::Payload;
pub use reply::AbortHandle;
use reply::Observer;
pub use shield::DetachOnDrop;
pub use shutdown::{RunningWorker, ShutdownTimeout};
pub use spawn_error::{SpawnError, SpawnErrorKind};
use vacancy::{Ticket, Vacancy};
/// A cross-thread join handle. Dropping it withdraws observation and requests cancellation.
///
/// Call `detach` to leave the task running instead.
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
    // Refuse new jobs. The worker keeps serving those it has.
    refusing: bool,
    closed: bool,
}

include!("runtime/return_steps.rs");
macro_rules! runtime_items { ($($i:item)*) => { $($i)* }; }
return_steps!(runtime_items);
include!("runtime/returns.rs");
include!("runtime/cleanup_steps.rs");
cleanup_steps!(runtime_items);
collection_steps!(runtime_items);

pub(crate) struct Collected<T>(pub(crate) Vec<T>);

impl<T> Collected<T> {
    pub(crate) fn into_vec(mut self) -> Vec<T> {
        take_collected(&mut self.0)
    }
}

impl<T> Drop for Collected<T> {
    fn drop(&mut self) {
        retire_collected(take_collected(&mut self.0), discard);
    }
}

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
    panic_steps!(runtime_items);

    // Take the pending panic, if any. Each payload is reported once.
    fn reason(&mut self) -> JoinError {
        self.take_reason()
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
    // Waiters for this inbox alone.
    pinned: Arc<Vacancy>,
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
            shard.pinned.offered();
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
        let outcome = panics.outcome(value);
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
    stealing: bool,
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

    /// Find the runtime that owns the current thread.
    ///
    /// Works in tasks on its workers, including their destructors, and in
    /// the future driven by [`Runtime::block_on`]. A task that blocks on
    /// another runtime sees that one until the call returns.
    ///
    /// # Errors
    /// Fails on every other thread, including blocking pool threads and a
    /// standalone [`LocalExecutor`].
    ///
    /// ```
    /// use ritsu::runtime::{Runtime, Spawner};
    ///
    /// let runtime = Runtime::new(2, 8).unwrap();
    /// let task = runtime.spawn(async {
    ///     let child = Spawner::current().unwrap().spawn(async { 42 });
    ///     child.unwrap().await.unwrap()
    /// });
    /// assert_eq!(runtime.block_on(task.unwrap()), Ok(42));
    /// assert!(Spawner::current().is_err());
    /// ```
    pub fn current() -> Result<Self, NoRuntime> {
        context::current()
    }

    /// Number of tasks that hold capacity: waiting for their first poll,
    /// running, or suspended.
    ///
    /// A finished task no longer counts once its result is visible. Each
    /// worker is counted at a slightly different time, so under load this is
    /// an estimate, and a task that is being stolen can be missed or counted
    /// twice. The result is exact while nothing is submitted, stolen or
    /// finished. It costs nothing until called, then a short visit to every
    /// worker. Futures driven by [`Runtime::block_on`] and tasks of a
    /// [`LocalExecutor`] do not count.
    pub fn outstanding_tasks(&self) -> usize {
        let count = |id| self.outstanding_on(id).unwrap_or(0);
        (0..self.worker_count()).map(count).sum()
    }

    /// Number of tasks that hold capacity of one worker, or None if the index
    /// does not exist. See [`Self::outstanding_tasks`].
    pub fn outstanding_on(&self, worker: usize) -> Option<usize> {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.atomic {
            return pool.get(worker).map(atomic_pool::Inbox::occupied);
        }
        let shard = self.shards.get(worker)?;
        let mut inbox = shard.lock().unwrap();
        shard.returns.drain(&mut inbox.live);
        Some(inbox.live)
    }

    /// Create a collection of owned children, joined as they finish.
    pub fn join_set<T>(&self) -> JoinSet<T> {
        JoinSet::new(self.clone())
    }

    /// Create a cancellation group of owned children with a common output type.
    pub fn group<T>(&self) -> TaskGroup<T> {
        TaskGroup {
            spawner: self.clone(),
            children: VecDeque::new(),
        }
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
        self.submit((start..workers).chain(0..start), future, self.stealing)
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
        admit_wait(&self.vacancy, future, |f| self.spawn_observed(f)).await
    }

    // Waiters of worker, or None if the index does not exist.
    fn pinned(&self, worker: usize) -> Option<&Arc<Vacancy>> {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.atomic {
            return pool.get(worker).map(atomic_pool::Inbox::pinned);
        }
        self.shards.get(worker).map(|shard| &shard.pinned)
    }

    fn answer_waiters(&self) {
        self.vacancy.closed();
        for id in 0..self.worker_count() {
            self.pinned(id).expect("worker index").closed();
        }
    }

    /// Assign the task exclusively to a zero-based worker index.
    ///
    /// Never waits for a free slot. A rejected future is returned in the error.
    /// See [`Self::spawn_on_wait`] for the waiting form.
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
    /// the error. See [`Self::spawn_preferred_wait`] for the waiting form.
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
        self.submit(std::iter::once(worker), future, self.stealing)
    }

    /// Wait for capacity on one worker, then submit as [`Self::spawn_on`]
    /// does.
    ///
    /// Returns the future in the error at once if the index does not exist,
    /// or if the runtime closes first. There is no other error.
    ///
    /// # Fairness and cancellation
    /// As for [`Self::spawn_wait`], with one line of waiters per worker. The
    /// line is shared with [`Self::spawn_preferred_wait`]. A free slot is
    /// offered to the oldest waiter in this line and to the oldest one in
    /// `spawn_wait`, and the first to submit takes it.
    ///
    /// # Deadlock
    /// A task that waits here for its own worker keeps a slot on it. If every
    /// task on that worker does so, none of them can continue, even while
    /// other workers are idle.
    ///
    /// ```
    /// use ritsu::Runtime;
    ///
    /// let runtime = Runtime::new(2, 1).unwrap();
    /// let spawner = runtime.spawner();
    /// let last = runtime.block_on(async {
    ///     for i in 0..8 {
    ///         // Capacity is one, so this waits for the previous task.
    ///         spawner.spawn_on_wait(1, async move { i }).await.unwrap().detach();
    ///     }
    ///     spawner.spawn_on_wait(1, async { 8 }).await.unwrap().await
    /// });
    /// assert_eq!(last, Ok(8));
    /// ```
    pub async fn spawn_on_wait<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        match self.pinned(worker) {
            Some(line) => admit_wait(line, future, |f| self.spawn_on(worker, f)).await,
            None => Err(SpawnError::new(SpawnErrorKind::InvalidWorker, future)),
        }
    }

    /// Wait for capacity on one worker, then submit as
    /// [`Self::spawn_preferred`] does.
    ///
    /// It never falls back to another worker for admission. With work
    /// stealing, an idle worker that takes a queued task from this one frees
    /// a slot here. Errors, fairness, cancellation and the risk of deadlock
    /// are those of [`Self::spawn_on_wait`].
    pub async fn spawn_preferred_wait<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        match self.pinned(worker) {
            Some(line) => admit_wait(line, future, |f| self.spawn_preferred(worker, f)).await,
            None => Err(SpawnError::new(SpawnErrorKind::InvalidWorker, future)),
        }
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
            if inbox.refusing || inbox.closed {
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

// Try once, then queue on the vacancy that hears of every slot submit can use.
async fn admit_wait<F, T>(
    vacancy: &Arc<Vacancy>,
    future: F,
    submit: impl Fn(F) -> Result<T, SpawnError<F>>,
) -> Result<T, SpawnError<F>> {
    crate::coop::checkpoint().await;
    let mut future = match submit(future) {
        Err(error) if error.is_full() => Some(error.into_inner()),
        done => return done,
    };
    let mut ticket = Ticket::new(vacancy.clone());
    poll_fn(|cx| {
        ticket.register(cx.waker().clone());
        let next = future.take().expect("polled after completion");
        match submit(next) {
            Err(error) if error.is_full() => {
                future = Some(error.into_inner());
                Poll::Pending
            }
            done => Poll::Ready(done),
        }
    })
    .await
}

/// Proof that no task is left and no submission can still succeed.
#[cfg(target_has_atomic = "64")]
type Vacated = Vec<atomic_pool::Lease>;
#[cfg(not(target_has_atomic = "64"))]
type Vacated = ();

impl Spawner {
    // Reject later submissions and answer those waiting for capacity.
    fn refuse(&self) {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.atomic {
            for inbox in pool.iter() {
                inbox.refuse();
            }
        }
        for shard in self.shards.iter() {
            shard.lock().unwrap().refusing = true;
        }
        self.answer_waiters();
    }

    // Call after refuse, and hold the result until admission is closed.
    fn vacated(&self) -> Option<Vacated> {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.atomic {
            return atomic_pool::claim_all(pool);
        }
        // A steal moves a reservation between inboxes, so look at all of
        // them at once. Steals use the same ascending lock order.
        let mut held = Vec::with_capacity(self.shards.len());
        for shard in self.shards.iter() {
            let mut inbox = shard.lock().unwrap();
            shard.returns.drain(&mut inbox.live);
            if inbox.live != 0 {
                return None;
            }
            held.push(inbox);
        }
        Some(Vacated::default())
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
        self.0.pinned.closed();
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
                    // The victim itself did gain a slot.
                    remote.pinned.offered();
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
    // A successful transfer ran vacancy callbacks after unlocking. They
    // can block until after a bounded shutdown has abandoned this worker.
    // Recheck before installing the job. Drop it outside the inbox lock.
    if scan && job.is_some() && owner.0.lock().unwrap().closed {
        return Dispatch::Stop;
    }
    match job {
        Some(entry) => Dispatch::Admit(entry, more || pool.is_some()),
        None => Dispatch::Wait,
    }
}

fn drive(owner: Owner, id: usize, pool: Option<Spawner>, driver: Option<Driver>) {
    let executor = LocalExecutor::with_driver(driver);
    let admit = poll_fn(|cx| {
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
    });
    executor.run_until_stopped(admit, 0, || owner.0.lock().unwrap().closed);
}

/// A fixed set of worker threads. Started tasks stay on their owner.
pub struct Runtime {
    spawner: Spawner,
    threads: Vec<JoinHandle<()>>,
    exits: Arc<shutdown::Exits>,
    io: IoDriver,
    polling: usize,
}

impl Runtime {
    /// Start fixed-owner workers with a positive per-worker limit on
    /// outstanding tasks. See [`Self::builder`] for other options.
    pub fn new(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::builder()
            .workers(workers)
            .capacity(capacity_per_worker)
            .build()
    }

    /// Enable stealing of unstarted jobs except those pinned by Spawner::spawn_on.
    pub fn with_work_stealing(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::builder()
            .workers(workers)
            .capacity(capacity_per_worker)
            .work_stealing(true)
            .build()
    }

    /// Configure a runtime. Same as [`RuntimeBuilder::new`].
    pub fn builder() -> RuntimeBuilder {
        RuntimeBuilder::new()
    }

    fn start(config: RuntimeBuilder) -> io::Result<Self> {
        use ExperimentalBackend as Backend;
        let RuntimeBuilder {
            workers,
            capacity,
            stealing,
            backend,
            io,
            ..
        } = config;
        // Atomic workers own their own admission table. Do not also
        // allocate a mutex inbox and discovery bitmap per worker.
        #[cfg(target_has_atomic = "64")]
        let atomic = matches!(
            backend,
            Backend::Atomic | Backend::AtomicSlots | Backend::Embedded
        );
        #[cfg(not(target_has_atomic = "64"))]
        let atomic = false;
        let shards = if atomic { 0 } else { workers };
        // Ticket workers always use the directory. Without stealing no job
        // is movable, so they never find one.
        let directory = !atomic && (stealing || backend != Backend::Mutex);
        let vacancy = Arc::<Vacancy>::default();
        let mut runtime = Self {
            spawner: Spawner {
                shards: (0..shards)
                    .map(|_| {
                        Arc::new(SharedInbox {
                            vacancy: vacancy.clone(),
                            ..SharedInbox::default()
                        })
                    })
                    .collect(),
                cursor: Arc::default(),
                stealing,
                #[cfg(target_has_atomic = "64")]
                inline: backend == Backend::Inline,
                #[cfg(target_has_atomic = "64")]
                atomic: atomic.then(|| {
                    let limit = if backend == Backend::Embedded {
                        config.embedded
                    } else {
                        0
                    };
                    (0..workers)
                        .map(|_| {
                            atomic_pool::Inbox::sharing(
                                capacity,
                                backend != Backend::Atomic,
                                limit,
                                stealing,
                                vacancy.clone(),
                            )
                        })
                        .collect()
                }),
                capacity,
                vacancy,
                directory: directory.then(|| {
                    Arc::new(Directory {
                        work: Bits::new(workers),
                        idle: Bits::new(workers),
                    })
                }),
            },
            threads: Vec::with_capacity(workers),
            exits: shutdown::Exits::new(workers),
            io,
            polling: 0,
        };
        for id in 0..workers {
            let owner = runtime
                .spawner
                .shards
                .get(id)
                .map(|shard| Owner(shard.clone(), id, runtime.spawner.directory.clone()));
            let pool = runtime.spawner.clone();
            let exits = runtime.exits.clone();
            // Fall back to the reactor thread, one worker at a time.
            let driver = match io {
                IoDriver::Worker => Driver::new().ok(),
                IoDriver::ReactorThread => None,
            };
            runtime.polling += usize::from(driver.is_some());
            #[cfg(target_has_atomic = "64")]
            let parker = driver.as_ref().map(Driver::parker).cloned();
            let worker = thread::Builder::new()
                .name(format!("{}-{id}", config.name))
                .spawn(move || {
                    // Dropped last. The thread is then done with user code.
                    let _exit = exits.enter(id);
                    // Outlives every task, so destructors can use it too.
                    let _context = context::enter(pool.clone());
                    match backend {
                        Backend::Mutex => {
                            drive(owner.unwrap(), id, stealing.then_some(pool), driver)
                        }
                        #[cfg(target_has_atomic = "64")]
                        Backend::Atomic | Backend::AtomicSlots | Backend::Embedded => {
                            atomic_pool::drive(pool.atomic.as_ref().unwrap(), id, capacity, driver);
                        }
                        #[cfg(target_has_atomic = "64")]
                        Backend::Ticket | Backend::Inline => {
                            ticket_pool::drive(owner.unwrap(), id, pool, driver)
                        }
                    }
                })?;
            #[cfg(target_has_atomic = "64")]
            if let Some(pool) = &runtime.spawner.atomic {
                pool[id].bind(sleeper::Unparker::choose(parker.as_ref(), worker.thread()));
            }
            runtime.threads.push(worker);
        }
        Ok(runtime)
    }

    /// Number of workers that wait for their own sockets. This is lower than
    /// the number of workers if some could not set this up. It is zero with
    /// [`IoDriver::ReactorThread`] and on targets other than Linux and macOS.
    pub fn polling_workers(&self) -> usize {
        self.polling
    }

    /// Number of tasks that hold capacity. See [`Spawner::outstanding_tasks`].
    pub fn outstanding_tasks(&self) -> usize {
        self.spawner.outstanding_tasks()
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

    /// Drive a future on the calling thread until it finishes.
    ///
    /// The future may hold non-Send values and borrow local ones. It runs on
    /// a [`LocalExecutor`], uses no worker and takes no capacity. Tasks it
    /// submits run on the workers and continue after this call returns.
    /// [`Spawner::current`] finds this runtime inside the future.
    ///
    /// # Panics
    /// Propagates a panic of the future. Panics when called from one of this
    /// runtime's own workers, which would stop the tasks being waited for.
    /// Await a task there instead.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        assert!(
            self.current_worker().is_none(),
            "Runtime::block_on called on a worker of the same runtime"
        );
        let _context = context::enter(self.spawner());
        LocalExecutor::with_io_driver(self.io).run_until(future)
    }

    /// Create a collection of owned children, joined as they finish.
    pub fn join_set<T>(&self) -> JoinSet<T> {
        self.spawner.join_set()
    }

    /// Create a cancellation group of owned children with a common output type.
    pub fn group<T>(&self) -> TaskGroup<T> {
        self.spawner.group()
    }

    // Tell every worker to exit after its current poll. Repeating is harmless.
    fn stop(&self) {
        #[cfg(target_has_atomic = "64")]
        if let Some(pool) = &self.spawner.atomic {
            for inbox in pool.iter() {
                inbox.close();
            }
        }
        for shard in self.spawner.shards.iter() {
            close(shard);
        }
        self.spawner.answer_waiters();
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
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

    /// Whether every child result has been collected.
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
    /// Dropping this wait cancels outstanding children and disposes of each
    /// already collected result under separate panic isolation.
    pub async fn join_all(mut self) -> Vec<Result<T, JoinError>> {
        let mut results = Collected(Vec::with_capacity(self.len()));
        while let Some(result) = self.join_next().await {
            results.0.push(result);
        }
        results.into_vec()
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
