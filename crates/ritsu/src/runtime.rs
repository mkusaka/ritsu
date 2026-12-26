//! Fixed-owner workers with bounded admission and cooperative shutdown.

use crate::{oneshot, Cancelled, LocalExecutor};
use std::collections::VecDeque;
use std::future::{poll_fn, Future};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::thread::{self, JoinHandle};

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

#[derive(Default)]
struct Inbox {
    queue: VecDeque<Job>,
    waiter: Option<Waker>,
    live: usize,
    closed: bool,
}

type Shard = Arc<Mutex<Inbox>>;

// A reservation covers the inbox, run queue, and waiting or running future.
struct Reservation(Weak<Mutex<Inbox>>);

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(shard) = self.0.upgrade() {
            shard.lock().unwrap().live -= 1;
        }
    }
}

// Keep this order: even when the executor shuts down before the first poll,
// destroy the payload and release capacity before closing the result channel.
struct Submitted<F: Future> {
    payload: Option<Pin<Box<F>>>,
    cancel: oneshot::Receiver<()>,
    reservation: Option<Reservation>,
    result: Option<oneshot::Sender<F::Output>>,
}

impl<F: Future> Future for Submitted<F> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if Pin::new(&mut this.cancel).poll(cx).is_ready() {
            return Poll::Ready(());
        }
        let future = this.payload.as_mut().unwrap().as_mut();
        match catch_unwind(AssertUnwindSafe(|| future.poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(()),
            Ok(Poll::Ready(value)) => {
                drop(this.payload.take());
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
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    result: oneshot::Receiver<T>,
}

impl<T> RemoteTask<T> {
    /// Request cancellation on the owner. A running poll may still complete.
    pub fn abort(&self) {
        let sender = self.cancel.lock().unwrap().take();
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

/// A shareable submission endpoint. It does not keep worker threads alive.
#[derive(Clone)]
pub struct Spawner {
    shards: Arc<[Shard]>,
    cursor: Arc<AtomicUsize>,
    capacity: usize,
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
            self.shards
                .iter()
                .cycle()
                .skip(start)
                .take(self.shards.len()),
            future,
        )
    }

    /// Assign the task exclusively to a zero-based worker index.
    pub fn spawn_on<F>(&self, worker: usize, future: F) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let shard = self.shards.get(worker).ok_or(SpawnError::InvalidWorker)?;
        self.submit(std::iter::once(shard), future)
    }

    fn submit<'a, F>(
        &self,
        targets: impl Iterator<Item = &'a Shard>,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let mut error = SpawnError::Closed;
        for shard in targets {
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
            inbox.queue.push_back(Box::pin(Submitted {
                payload: Some(Box::pin(future)),
                cancel,
                reservation: Some(Reservation(Arc::downgrade(shard))),
                result: Some(result),
            }));
            let waiter = inbox.waiter.take();
            drop(inbox);
            if let Some(waker) = waiter {
                waker.wake();
            }
            return Ok(RemoteTask {
                cancel: Mutex::new(Some(abort)),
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

struct Owner(Shard);

impl Drop for Owner {
    fn drop(&mut self) {
        close(&self.0);
        let discarded = std::mem::take(&mut self.0.lock().unwrap().queue);
        drop(discarded);
    }
}

fn drive(owner: Owner) {
    let executor = LocalExecutor::new();
    executor.run_until(poll_fn(|cx| {
        let mut inbox = owner.0.lock().unwrap();
        if inbox.closed {
            return Poll::Ready(());
        }
        let job = inbox.queue.pop_front();
        let more = !inbox.queue.is_empty();
        inbox.waiter = Some(cx.waker().clone());
        drop(inbox);
        if let Some(job) = job {
            executor.spawn_local(job).detach();
        }
        // One admission per root poll leaves one tick for runnable local jobs.
        if more {
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    }));
}

/// A fixed set of worker threads. Each accepted future stays on its owner.
pub struct Runtime {
    spawner: Spawner,
    threads: Vec<JoinHandle<()>>,
}

impl Runtime {
    /// Start workers with a positive per-worker limit on outstanding tasks.
    pub fn new(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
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
            },
            threads: Vec::new(),
        };
        for (id, shard) in runtime.spawner.shards.iter().enumerate() {
            let owner = Owner(shard.clone());
            let worker = thread::Builder::new()
                .name(format!("ritsu-{id}"))
                .spawn(move || drive(owner))?;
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
