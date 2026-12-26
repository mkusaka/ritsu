//! Fixed-owner workers with bounded admission and cooperative shutdown.

use crate::{oneshot, Cancelled, LocalExecutor};
use std::future::{poll_fn, Future};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::thread::{self, JoinHandle};
use verus_memory::AdmissionDeque;

trait Job: Future<Output = ()> + Send {
    fn reservation(&mut self) -> &mut Reservation;
}

struct Entry {
    job: Box<dyn Job>,
    movable: bool,
}

#[derive(Default)]
struct Inbox {
    queue: AdmissionDeque<Entry>,
    movable: usize,
    waiter: Option<Waker>,
    live: usize,
    closed: bool,
}

type Shard = Arc<Mutex<Inbox>>;

// A reservation covers the inbox, run queue, and waiting or running future.
struct Reservation(Weak<Mutex<Inbox>>, Option<usize>);

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(shard) = self.0.upgrade() {
            let mut inbox = shard.lock().unwrap();
            let was_full = self.1 == Some(inbox.live);
            inbox.live -= 1;
            // A saturated thief may have skipped a previous notification.
            if was_full {
                let waiter = inbox.waiter.take();
                drop(inbox);
                if let Some(waker) = waiter {
                    waker.wake();
                }
            }
        }
    }
}

// Keep this order: even when the executor shuts down before the first poll,
// destroy the payload and release capacity before closing the result channel.
pin_project_lite::pin_project! {
struct Submitted<F: Future> {
    #[pin]
    payload: Option<F>,
    cancel: oneshot::Receiver<()>,
    reservation: Option<Reservation>,
    result: Option<oneshot::Sender<F::Output>>,
}

}
impl<F: Future + Send> Job for Submitted<F>
where
    F::Output: Send,
{
    fn reservation(&mut self) -> &mut Reservation {
        self.reservation.as_mut().unwrap()
    }
}

impl<F: Future> Future for Submitted<F> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut this = self.project();
        if Pin::new(this.cancel).poll(cx).is_ready() {
            return Poll::Ready(());
        }
        let future = this.payload.as_mut().as_pin_mut().unwrap();
        match catch_unwind(AssertUnwindSafe(|| future.poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(()),
            Ok(Poll::Ready(value)) => {
                this.payload.set(None);
                drop(this.reservation.take());
                let _ = this.result.take().unwrap().send(value);
                Poll::Ready(())
            }
        }
    }
}

/// A cross-thread join handle. Dropping it requests cancellation.
#[must_use = "keep the handle until completion or the task will be cancelled"]
pub struct RemoteTask<T> {
    cancel: Mutex<Cancel>,
    result: oneshot::Receiver<T>,
}

type Signal = Mutex<Option<oneshot::Sender<()>>>;
enum Cancel {
    Direct(Option<oneshot::Sender<()>>),
    Shared(Arc<Signal>),
}

/// Does not keep a task alive. The join handle still owns cancellation on drop.
#[derive(Clone)]
pub struct AbortHandle(Weak<Signal>);
impl AbortHandle {
    pub fn abort(&self) {
        if let Some(shared) = self.0.upgrade() {
            let sender = shared.lock().unwrap().take();
            drop(sender);
        }
    }
}

impl<T> RemoteTask<T> {
    /// Split cancellation from observation only on demand.
    pub fn abort_handle(&self) -> AbortHandle {
        let mut cancel = self.cancel.lock().unwrap();
        if let Cancel::Direct(sender) = &mut *cancel {
            *cancel = Cancel::Shared(Arc::new(Mutex::new(sender.take())));
        }
        let Cancel::Shared(shared) = &*cancel else {
            unreachable!()
        };
        AbortHandle(Arc::downgrade(shared))
    }

    /// Request cancellation on the owner. A running poll may still complete.
    pub fn abort(&self) {
        let mut cancel = self.cancel.lock().unwrap();
        let sender = match &mut *cancel {
            Cancel::Direct(sender) => sender.take(),
            Cancel::Shared(shared) => shared.lock().unwrap().take(),
        };
        drop(cancel);
        drop(sender);
    }
}

impl<T> Future for RemoteTask<T> {
    type Output = Result<T, Cancelled>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.get_mut().result)
            .poll(cx)
            .map_err(|_| Cancelled)
    }
}

/// Admission never waits for a free slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnError {
    Full,
    Closed,
    InvalidWorker,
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
        std::sync::atomic::fence(Ordering::SeqCst);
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
    capacity: usize,
    directory: Option<Arc<Directory>>,
}

impl Spawner {
    /// Try each worker once, starting at a rotating index.
    pub fn spawn<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let start = self.cursor.fetch_add(1, Ordering::Relaxed) % self.shards.len();
        self.submit(
            (start..self.shards.len()).chain(0..start),
            future,
            self.directory.is_some(),
        )
    }

    /// Assign the task exclusively to a zero-based worker index.
    pub fn spawn_on<F>(&self, worker: usize, future: F) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.shards.get(worker).ok_or(SpawnError::InvalidWorker)?;
        self.submit(std::iter::once(worker), future, false)
    }

    /// Admit only at this index. Other workers may claim the job before it
    /// starts if work stealing is enabled.
    pub fn spawn_preferred<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.shards.get(worker).ok_or(SpawnError::InvalidWorker)?;
        self.submit(std::iter::once(worker), future, self.directory.is_some())
    }

    fn submit<F>(
        &self,
        targets: impl Iterator<Item = usize>,
        future: F,
        movable: bool,
    ) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let mut error = SpawnError::Closed;
        for id in targets {
            let shard = &self.shards[id];
            let mut inbox = shard.lock().unwrap();
            if inbox.closed {
                continue;
            }
            if inbox.live == self.capacity {
                error = SpawnError::Full;
                continue;
            }
            let (abort, cancel) = oneshot::channel();
            let (result, join) = oneshot::channel();
            inbox.live += 1;
            inbox.queue.push_back(
                Entry {
                    movable,
                    job: Box::new(Submitted {
                        payload: Some(future),
                        cancel,
                        reservation: Some(Reservation(
                            Arc::downgrade(shard),
                            self.directory.is_some().then_some(self.capacity),
                        )),
                        result: Some(result),
                    }),
                },
                movable,
            );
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
            return Ok(RemoteTask {
                cancel: Mutex::new(Cancel::Direct(Some(abort))),
                result: join,
            });
        }
        Err(error)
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
                    src.live -= 1;
                    dst.live += 1;
                    return Some(entry);
                }
            }
        }
        None
    }
}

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
    inbox.waiter = Some(waiter.clone());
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
        if job.is_none() && inbox.live < pool.capacity {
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
                let future: Pin<Box<dyn Job>> = Box::into_pin(entry.job);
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

    fn start(workers: usize, capacity_per_worker: usize, backend: Backend) -> io::Result<Self> {
        let stealing = !matches!(backend, Backend::Fixed);
        if workers == 0 || capacity_per_worker == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero workers or capacity",
            ));
        }
        let mut runtime = Self {
            spawner: Spawner {
                shards: (0..workers).map(|_| Shard::default()).collect(),
                cursor: Arc::default(),
                capacity: capacity_per_worker,
                directory: stealing.then(|| {
                    Arc::new(Directory {
                        work: Bits::new(workers),
                        idle: Bits::new(workers),
                    })
                }),
            },
            threads: Vec::new(),
        };
        for (id, shard) in runtime.spawner.shards.iter().enumerate() {
            let owner = Owner(shard.clone(), id, runtime.spawner.directory.clone());
            let pool = stealing.then(|| runtime.spawner.clone());
            let worker = thread::Builder::new()
                .name(format!("ritsu-{id}"))
                .spawn(move || match backend {
                    Backend::Fixed | Backend::Stealing => drive(owner, id, pool),
                    #[cfg(target_has_atomic = "64")]
                    Backend::TicketStealing => ticket_pool::drive(owner, id, pool.unwrap()),
                })?;
            runtime.threads.push(worker);
        }
        Ok(runtime)
    }

    /// Return a clonable submission endpoint for arbitrary threads.
    pub fn spawner(&self) -> Spawner {
        self.spawner.clone()
    }

    /// Submit a future without blocking for capacity.
    pub fn spawn<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn(future)
    }

    pub fn join_set<T>(&self) -> JoinSet<T> {
        JoinSet {
            spawner: self.spawner(),
            tasks: Default::default(),
            order: Vec::new(),
        }
    }

    /// Create a cancellation group of owned children with a common output type.
    pub fn group<T>(&self) -> TaskGroup<T> {
        TaskGroup {
            spawner: self.spawner(),
            children: Vec::new(),
        }
    }

    /// Close admission, cancel outstanding work, and join workers.
    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        for shard in self.spawner.shards.iter() {
            close(shard);
        }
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
    children: Vec<RemoteTask<T>>,
}

impl<T: Send + 'static> TaskGroup<T> {
    /// Start a child and retain its join handle in the group.
    pub fn spawn(
        &mut self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Result<(), SpawnError> {
        self.children.push(self.spawner.spawn(future)?);
        Ok(())
    }

    /// Request cancellation for every child without waiting.
    pub fn abort_all(&self) {
        for child in &self.children {
            child.abort();
        }
    }

    /// Wait for all children and return results in submission order.
    pub async fn join_all(self) -> Vec<Result<T, Cancelled>> {
        let mut results = Vec::with_capacity(self.children.len());
        for child in self.children {
            results.push(child.await);
        }
        results
    }
}

/// A cancellation-safe collection. Results are returned in observed
/// readiness order. Simultaneously ready children have no ordering guarantee.
pub struct JoinSet<T> {
    spawner: Spawner,
    tasks: verus_memory::Arena<RemoteTask<T>>,
    order: Vec<verus_memory::Key>,
}
impl<T: Send + 'static> JoinSet<T> {
    pub fn len(&self) -> usize {
        self.tasks.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }
    pub fn spawn(
        &mut self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Result<verus_memory::Key, SpawnError> {
        let key = self.tasks.insert(self.spawner.spawn(future)?);
        self.order.push(key);
        Ok(key)
    }
    pub fn abort_handle(&self, key: verus_memory::Key) -> Option<AbortHandle> {
        self.tasks.get(key).map(RemoteTask::abort_handle)
    }
    pub fn abort_all(&self) {
        for key in &self.order {
            self.tasks.get(*key).unwrap().abort();
        }
    }
    pub async fn join_next(&mut self) -> Option<(verus_memory::Key, Result<T, Cancelled>)> {
        if self.order.is_empty() {
            return None;
        }
        crate::coop::checkpoint().await;
        poll_fn(|cx| {
            for (i, key) in self.order.iter().copied().enumerate() {
                if let Poll::Ready(result) = Pin::new(self.tasks.get_mut(key).unwrap()).poll(cx) {
                    self.order.swap_remove(i);
                    self.tasks.remove(key);
                    return Poll::Ready(Some((key, result)));
                }
            }
            Poll::Pending
        })
        .await
    }
}
#[cfg(test)]
mod tests {
    use super::{Bits, WORD};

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
