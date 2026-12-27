//! Threads for blocking operations.
//!
//! [`spawn`] uses a pool shared by the whole process. A [`Pool`] has a fixed
//! number of threads and its own queue, and can be drained.
use crate::channel::oneshot::{self, channel, Receiver};
use crate::channel::{bounded, Sender, TrySendError};
use std::{
    fmt,
    future::Future,
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    sync::Arc,
    task::Poll,
    thread,
};
mod drain_poll;
mod shared;
pub use shared::{set_max_threads, spawn, JobError};
pub(crate) use shared::{spawn_in, Class};

#[path = "blocking_steps.rs"]
mod blocking_steps;
use blocking_steps::finish_job;

// A panic payload can itself panic on Drop. Limit disposal to one
// attempt so a hostile destructor cannot recursively kill a worker.
fn dispose(value: impl Sized) {
    if let Err(secondary) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        if !secondary.is::<String>() && !secondary.is::<&'static str>() {
            std::mem::forget(secondary);
        }
    }
}

// Check every poll. A waiter can migrate after subscribing, including
// into a callback on the very thread whose exit it awaits.
pub(crate) async fn guarded_drain(
    blocked: impl Fn() -> bool,
    wait: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    let mut wait = std::pin::pin!(wait);
    std::future::poll_fn(|cx| {
        drain_poll::poll_unless_blocked(blocked(), || wait.as_mut().poll(cx))
            .unwrap_or_else(|| Poll::Ready(Err(io::ErrorKind::WouldBlock.into())))
    })
    .await
}

include!("worker_error_steps.rs");
use std::sync::atomic::{AtomicBool, Ordering};
macro_rules! worker_items { ($($item:item)*) => { $($item)* }; }
worker_error_steps!(worker_items);

pub(crate) struct BlockingGroup {
    remaining: crate::sync::InlineLatch,
    failed: std::sync::atomic::AtomicBool,
}

pub(crate) struct WorkerExit(Arc<BlockingGroup>);

impl Drop for WorkerExit {
    fn drop(&mut self) {
        depart(&self.0.failed, thread::panicking(), || {
            let _ = isolated(|| self.0.remaining.count_down());
        });
    }
}

impl BlockingGroup {
    pub(crate) fn new(count: usize) -> Arc<Self> {
        Arc::new(Self {
            remaining: crate::sync::InlineLatch::new(count),
            failed: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub(crate) fn worker(self: &Arc<Self>) -> WorkerExit {
        WorkerExit(self.clone())
    }

    #[cfg(test)]
    pub(crate) fn remaining(&self) -> usize {
        self.remaining.remaining()
    }

    pub(crate) async fn drain(
        &self,
        workers: &[thread::JoinHandle<()>],
        close: impl FnOnce(),
    ) -> io::Result<()> {
        guarded_drain(
            || {
                let me = thread::current().id();
                workers.iter().any(|h| h.thread().id() == me)
            },
            async {
                close();
                self.remaining.wait().await;
                if failed_worker(&self.failed) {
                    return Err(io::Error::other("blocking worker panicked"));
                }
                Ok(())
            },
        )
        .await
    }
}

type Job = Box<dyn FnOnce() + Send>;
/// A fixed number of threads for blocking work, with a bounded queue.
///
/// Dropping the pool stops admission and lets the threads finish accepted jobs
/// in the background. Use [`Pool::shutdown`] or [`Pool::drain`] to wait.
///
/// ```
/// use ritsu::{blocking::Pool, LocalExecutor};
///
/// let pool = Pool::new(2, 16).unwrap();
/// LocalExecutor::new().run_until(async {
///     let sum = pool.submit(|| (1..=100u32).sum::<u32>()).unwrap();
///     assert_eq!(sum.await, Ok(5050));
///
///     // A panicking job closes its receiver. The worker survives.
///     let failed = pool.submit_wait(|| -> u32 { std::panic::resume_unwind(Box::new(())) });
///     assert!(failed.await.unwrap().await.is_err());
/// });
/// pool.shutdown();
/// ```
pub struct Pool {
    tx: Option<Sender<Job>>,
    workers: Vec<thread::JoinHandle<()>>,
    group: Arc<BlockingGroup>,
}
/// Why a job was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectedKind {
    /// The queue is at capacity.
    Full,
    /// The pool no longer accepts jobs.
    Closed,
}

/// A job that was not accepted. It has not run and can be taken back.
///
/// ```
/// use ritsu::blocking::Pool;
///
/// let pool = Pool::new(1, 1).unwrap();
/// let (release, wait) = std::sync::mpsc::channel::<()>();
/// pool.submit(move || wait.recv()).unwrap();
/// // Fill the queue behind the running job.
/// let rejected = loop {
///     if let Err(rejected) = pool.submit(|| 42) {
///         break rejected;
///     }
/// };
/// assert!(rejected.is_full());
/// let job = rejected.into_inner();
/// assert_eq!(job(), 42);
/// drop(release);
/// pool.shutdown();
/// ```
pub struct Rejected<F> {
    kind: RejectedKind,
    job: F,
}

impl<F> Rejected<F> {
    /// The reason for the rejection.
    pub fn kind(&self) -> RejectedKind {
        self.kind
    }
    /// The queue was at capacity.
    pub fn is_full(&self) -> bool {
        self.kind == RejectedKind::Full
    }
    /// The pool no longer accepts jobs.
    pub fn is_closed(&self) -> bool {
        self.kind == RejectedKind::Closed
    }
    /// Take back the job that was not run.
    pub fn into_inner(self) -> F {
        self.job
    }
}

impl<F> fmt::Debug for Rejected<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rejected")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl<F> fmt::Display for Rejected<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.kind {
            RejectedKind::Full => "the blocking pool is at capacity",
            RejectedKind::Closed => "the blocking pool is shut down",
        })
    }
}

impl<F> std::error::Error for Rejected<F> {}

pub(crate) fn isolated<T>(f: impl FnOnce() -> T) -> Result<T, ()> {
    caught(f).map_err(dispose)
}

// The caller owns the payload. Its destructor may itself panic, so discard
// an unwanted payload under another isolated call.
pub(crate) fn caught<T>(f: impl FnOnce() -> T) -> thread::Result<T> {
    catch_unwind(AssertUnwindSafe(f))
}

impl Pool {
    /// Start `workers` threads with room for `capacity` waiting jobs. Jobs that
    /// are already running do not count.
    ///
    /// # Errors
    /// Returns `InvalidInput` if either argument is zero, or the error from
    /// starting a thread.
    pub fn new(workers: usize, capacity: usize) -> io::Result<Self> {
        if workers == 0 || capacity == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (tx, rx) = bounded::<Job>(capacity);
        let mut pool = Self {
            tx: Some(tx),
            workers: Vec::new(),
            group: BlockingGroup::new(workers),
        };
        for i in 0..workers {
            let rx = rx.clone();
            let exit = pool.group.worker();
            pool.workers.push(
                thread::Builder::new()
                    .name(format!("ritsu-blocking-{i}"))
                    .spawn(move || {
                        let _exit = exit;
                        let inbox = rx;
                        loop {
                            let next = inbox.recv_blocking();
                            let Ok(job) = next else { break };
                            let _ = isolated(job);
                        }
                    })?,
            );
        }
        Ok(pool)
    }
    /// Queue a job without waiting for capacity.
    ///
    /// The receiver yields the result, or an error if the job panics. Dropping the
    /// receiver does not stop the job. It only discards the output.
    pub fn submit<T, F>(&self, f: F) -> Result<Receiver<T>, Rejected<F>>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let (reply, rx) = channel();
        self.tx
            .as_ref()
            .unwrap()
            .try_send_with(f, |f| pack(f, reply))
            .map_err(rejected)?;
        Ok(rx)
    }
    /// Queue a job, waiting for capacity. The result only confirms admission.
    /// Await the returned receiver for the output.
    ///
    /// Dropping this future before admission drops the closure unrun. After
    /// admission the job runs to completion regardless of the receiver.
    /// It is rejected only when the pool closes.
    pub fn submit_wait<T, F>(
        &self,
        f: F,
    ) -> impl Future<Output = Result<Receiver<T>, Rejected<F>>> + '_
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        // Install the guard before the future owns the unpolled closure.
        let mut input = crate::channel::SendInput(Some(f));
        async move {
            let (reply, rx) = channel();
            self.tx
                .as_ref()
                .unwrap()
                .send_with(input.take(), |f| pack(f, reply))
                .await
                .map_err(|error| Rejected {
                    kind: RejectedKind::Closed,
                    job: error.into_inner(),
                })?;
            Ok(rx)
        }
    }
    /// Queue reading a whole file, without waiting for capacity. A rejection
    /// returns the path.
    pub fn read(&self, path: PathBuf) -> Result<Receiver<io::Result<Vec<u8>>>, Rejected<PathBuf>> {
        let (reply, rx) = channel();
        self.tx
            .as_ref()
            .unwrap()
            .try_send_with(path, |path| pack(move || std::fs::read(path), reply))
            .map_err(rejected)?;
        Ok(rx)
    }
    /// Close admission and wait for all accepted work to leave the pool.
    /// A cancelled wait leaves admission closed. Repeated waits are valid.
    /// Polling on a worker returns WouldBlock. Use shutdown for OS joins.
    /// A job cannot be interrupted, so one that never ends blocks this wait.
    /// Bound it with a [timeout](crate::time::timeout).
    pub async fn drain(&self) -> io::Result<()> {
        self.group
            .drain(&self.workers, || {
                self.tx.as_ref().unwrap().close_guarded();
            })
            .await
    }

    /// Stop admission, finish all accepted jobs and join the threads. Blocks the
    /// calling thread, without limit if a job never ends. Dropping the pool does
    /// not wait. When called from a job of this pool it returns without waiting.
    pub fn shutdown(mut self) {
        drop(self.tx.take());
        if self
            .workers
            .iter()
            .any(|h| h.thread().id() == thread::current().id())
        {
            return;
        }
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
    }
}

fn rejected<F>(error: TrySendError<F>) -> Rejected<F> {
    Rejected {
        kind: if error.is_full() {
            RejectedKind::Full
        } else {
            RejectedKind::Closed
        },
        job: error.into_inner(),
    }
}

fn pack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, tx: oneshot::Sender<T>) -> Job {
    Box::new(move || {
        // Keep the sender outside the job's unwind. Its notification
        // may itself panic when the receiver registered a custom waker.
        finish_job(
            tx,
            catch_unwind(AssertUnwindSafe(f)),
            |sender, value| {
                let _ = sender.send(value);
            },
            |sender, payload| {
                let _ = isolated(|| drop(sender));
                dispose(payload);
            },
        )
    })
}

#[cfg(test)]
mod drain_tests {
    use std::task::Context;
    #[test]
    fn migration_to_owner_drops_the_wait_before_repoll() {
        use super::*;
        use std::task::Waker;
        let owner = thread::current().id();
        let latch = crate::sync::InlineLatch::new(1);
        let mut wait = std::pin::pin!(guarded_drain(|| thread::current().id() == owner, async {
            latch.wait().await;
            Ok(())
        },));
        thread::scope(|s| {
            let mut other = wait.as_mut();
            s.spawn(move || {
                assert!(other
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
            });
        });
        let result = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        assert!(matches!(result, Poll::Ready(Err(e)) if e.kind()==io::ErrorKind::WouldBlock));
        assert_eq!(latch.remaining(), 1);
        assert!(latch.count_down());
    }

    #[test]
    fn failed_worker_sets_error_before_last_drain_wake() {
        use super::*;
        use std::sync::atomic::{AtomicBool, Ordering};
        let group = Arc::new(BlockingGroup {
            remaining: crate::sync::InlineLatch::new(2),
            failed: AtomicBool::new(false),
        });
        let error = group.worker();
        let survivor = group.worker();
        let task = thread::spawn(move || {
            let _worker = error;
            panic!("synthetic worker exit");
        });
        assert!(task.join().is_err());
        assert!(group.failed.load(Ordering::Acquire));
        assert_eq!(group.remaining.remaining(), 1);
        drop(survivor);
        crate::LocalExecutor::new().run_until(group.remaining.wait());
        assert_eq!(group.remaining.remaining(), 0);
    }
}
