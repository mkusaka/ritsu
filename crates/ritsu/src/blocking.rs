//! Fixed worker count and bounded admission for blocking operations.
use crate::channel::{bounded, Sender, TrySendError};
use crate::oneshot::{channel, Receiver};
use std::{
    future::Future,
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
    task::Poll,
    thread,
};
include!("blocking_steps.rs");
macro_rules! plain {
    ($item:item) => {
        $item
    };
}
blocking_steps!(plain);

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
        if blocked() {
            Poll::Ready(Err(io::ErrorKind::WouldBlock.into()))
        } else {
            wait.as_mut().poll(cx)
        }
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
/// Why a job was not accepted. The closure is dropped and not returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Rejected {
    /// The queue is at capacity.
    Full,
    /// The pool no longer accepts jobs.
    Closed,
}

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
    pub fn submit<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Receiver<T>, Rejected> {
        let (job, rx) = pack(f);
        self.tx
            .as_ref()
            .unwrap()
            .try_send(job)
            .map_err(|err| match err {
                TrySendError::Full(_) => Rejected::Full,
                TrySendError::Closed(_) => Rejected::Closed,
            })?;
        Ok(rx)
    }
    /// Queue a job, waiting for capacity. The result only confirms admission.
    /// Await the returned receiver for the output.
    ///
    /// Dropping this future before admission drops the closure unrun. After
    /// admission the job runs to completion regardless of the receiver.
    pub async fn submit_wait<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Receiver<T>, Rejected> {
        let (job, rx) = pack(f);
        self.tx
            .as_ref()
            .unwrap()
            .send(job)
            .await
            .map_err(|_| Rejected::Closed)?;
        Ok(rx)
    }
    /// Queue reading a whole file, without waiting for capacity.
    pub fn read(
        &self,
        path: std::path::PathBuf,
    ) -> Result<Receiver<io::Result<Vec<u8>>>, Rejected> {
        self.submit(move || std::fs::read(path))
    }
    /// Close admission and wait for all accepted work to leave the pool.
    /// A cancelled wait leaves admission closed. Repeated waits are valid.
    /// Polling on a worker returns WouldBlock. Use shutdown for OS joins.
    pub async fn drain(&self) -> io::Result<()> {
        self.group
            .drain(&self.workers, || {
                self.tx.as_ref().unwrap().close_guarded();
            })
            .await
    }

    /// Stop admission, finish all accepted jobs and join the threads. Blocks the
    /// calling thread. When called from a job of this pool it returns without
    /// waiting.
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

fn pack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> (Job, Receiver<T>) {
    let (tx, rx) = channel();
    (
        Box::new(move || {
            // Keep the sender outside the job's unwind. Its notification
            // may itself panic when the receiver registered a custom waker.
            match finish_job(tx, catch_unwind(AssertUnwindSafe(f))) {
                Ok((sender, value)) => {
                    let _ = sender.send(value);
                }
                Err((sender, payload)) => {
                    let _ = isolated(|| drop(sender));
                    dispose(payload);
                }
            }
        }),
        rx,
    )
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
