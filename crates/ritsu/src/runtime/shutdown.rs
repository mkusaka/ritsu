//! Shutdown with a deadline, and shutdown that lets accepted tasks finish.
//!
//! A worker can only stop between polls, so a blocking poll or destructor
//! keeps its thread. A bounded shutdown gives such a thread up. The thread
//! still owns its tasks and destroys them itself once the call returns.
use super::{Arc, Mutex, Runtime, Ticket};
use crate::timed::TimedCondvar;
use std::{
    fmt,
    task::{Wake, Waker},
    thread,
    time::{Duration, Instant},
};

// Which worker threads have not yet left their loop. Only plain data changes
// under the lock, so it is never poisoned.
pub(super) struct Exits {
    running: Mutex<Vec<bool>>,
    // Only the thread that shuts the runtime down waits.
    changed: TimedCondvar,
    #[cfg(feature = "diagnostics")]
    labels: Vec<Arc<crate::diagnostics::Labels>>,
}

/// Reports the exit of one worker when dropped, including on unwinding.
pub(super) struct Exit(Arc<Exits>, usize);

impl Drop for Exit {
    fn drop(&mut self) {
        self.0.running.lock().unwrap()[self.1] = false;
        self.0.changed.notify_one();
    }
}

impl Exits {
    pub(super) fn new(workers: usize) -> Arc<Self> {
        Arc::new(Self {
            running: Mutex::new(vec![true; workers]),
            changed: TimedCondvar::default(),
            #[cfg(feature = "diagnostics")]
            labels: (0..workers).map(|_| Arc::default()).collect(),
        })
    }

    /// Call on the worker thread, before anything that can hold a task.
    pub(super) fn enter(self: &Arc<Self>, id: usize) -> Exit {
        #[cfg(feature = "diagnostics")]
        crate::diagnostics::label_thread(self.labels[id].clone());
        Exit(self.clone(), id)
    }

    // Everyone still running at the deadline, except the caller itself.
    fn wait(&self, caller: Option<usize>, deadline: Option<Instant>) -> Vec<RunningWorker> {
        let mut running = self.running.lock().unwrap();
        loop {
            let left = (0..running.len()).filter(|&id| running[id] && Some(id) != caller);
            if left.clone().next().is_none() {
                return Vec::new();
            }
            running = match deadline.map(|at| at.saturating_duration_since(Instant::now())) {
                None => self.changed.wait(running).unwrap(),
                Some(Duration::ZERO) => {
                    return left
                        .map(|index| RunningWorker {
                            index,
                            #[cfg(feature = "diagnostics")]
                            task: self.labels[index].lock().unwrap().last().copied(),
                        })
                        .collect();
                }
                Some(rest) => self.changed.wait_timeout(&self.running, running, rest),
            };
        }
    }
}

/// A worker thread that was still busy when a bounded shutdown gave up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWorker {
    index: usize,
    #[cfg(feature = "diagnostics")]
    task: Option<&'static str>,
}

impl RunningWorker {
    /// The zero-based worker index, as in
    /// [`Spawner::spawn_on`](super::Spawner::spawn_on). The thread name ends
    /// with it.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The innermost future being polled or destroyed that was wrapped with
    /// [`diagnostics::instrument`](crate::diagnostics::instrument).
    #[cfg(feature = "diagnostics")]
    pub fn task_name(&self) -> Option<&'static str> {
        self.task
    }
}

impl fmt::Display for RunningWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "worker {}", self.index)?;
        #[cfg(feature = "diagnostics")]
        if let Some(name) = self.task {
            write!(f, " in {name:?}")?;
        }
        Ok(())
    }
}

/// Some worker threads did not stop in time and were left behind.
///
/// Returned by [`Runtime::shutdown_timeout`] and
/// [`Runtime::shutdown_graceful`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShutdownTimeout(Vec<RunningWorker>);

impl ShutdownTimeout {
    /// The workers still running at the deadline, by ascending index. Never
    /// empty. Each may have stopped since.
    pub fn workers(&self) -> &[RunningWorker] {
        &self.0
    }
}

impl fmt::Display for ShutdownTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("still running after shutdown: ")?;
        for (i, worker) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            worker.fmt(f)?;
        }
        Ok(())
    }
}

impl std::error::Error for ShutdownTimeout {}

// Wakes the draining thread without touching its park token, which an
// enclosing executor may rely on.
#[derive(Default)]
struct Bell {
    rung: Mutex<bool>,
    changed: TimedCondvar,
}

impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        *self.rung.lock().unwrap() = true;
        self.changed.notify_one();
    }
}

impl Bell {
    // Returns false once the deadline has passed.
    fn wait(&self, deadline: Option<Instant>) -> bool {
        let mut rung = self.rung.lock().unwrap();
        while !*rung {
            rung = match deadline.map(|at| at.saturating_duration_since(Instant::now())) {
                None => self.changed.wait(rung).unwrap(),
                Some(Duration::ZERO) => return false,
                Some(rest) => self.changed.wait_timeout(&self.rung, rung, rest),
            };
        }
        *rung = false;
        true
    }
}

// A limit too large to represent means no limit.
fn deadline(limit: Duration) -> Option<Instant> {
    Instant::now().checked_add(limit)
}

impl Runtime {
    /// Close admission, cancel outstanding work, and join workers.
    ///
    /// Waits without limit for polls and destructors in progress. One that
    /// blocks forever blocks this call too, and so does dropping the runtime.
    /// See [`Self::shutdown_timeout`].
    pub fn shutdown(self) {
        drop(self);
    }

    /// Close admission, cancel outstanding work, and wait at most `limit` for
    /// the workers to stop.
    ///
    /// Blocks the calling thread. On success every worker thread has been
    /// joined and every task destroyed, as after [`Self::shutdown`].
    ///
    /// # Abandoned workers
    /// A worker cannot be interrupted inside a poll or a destructor. If one is
    /// still there at the deadline its thread is detached and reported in the
    /// error. When the blocking call returns, that worker starts no other
    /// poll, destroys its tasks on its own thread and exits. Until then:
    ///
    /// - All tasks assigned to it keep their payloads, including tasks that
    ///   have not started. Exiting the process first skips their destructors.
    /// - Handles to those tasks stay pending. They resolve once the worker
    ///   destroys the tasks. Dropping or aborting a handle does not block.
    /// - Submissions fail with `Closed`, as they do for the whole runtime.
    ///
    /// Tasks on workers that stopped in time are already destroyed and their
    /// handles resolved.
    ///
    /// # Limits of the bound
    /// A worker that has left its loop is joined, so a thread-local destructor
    /// that blocks can exceed the limit.
    ///
    /// Wakers of tasks waiting in [`Spawner::spawn_wait`](super::Spawner::spawn_wait)
    /// run on a thread of their own, or on a worker that ends. One that blocks holds
    /// up the wakers behind it, and a worker that calls it is reported. If no
    /// thread can be started, they run on the calling thread.
    ///
    /// Await nothing without a limit before this call, or it is never reached. A
    /// task that blocks its worker cannot be dropped, so its handle does not
    /// resolve after an abort, and waiting for a task group, a
    /// [`JoinSet`](super::JoinSet) or a [`WaitGroup`](crate::sync::WaitGroup) that
    /// contains it does not end. Dropping a runtime also waits without limit.
    ///
    /// Called on one of this runtime's own workers, it neither waits for nor
    /// reports that worker, which stops after the current poll.
    ///
    /// ```
    /// use ritsu::Runtime;
    /// use std::{sync::mpsc, time::Duration};
    ///
    /// let runtime = Runtime::new(2, 8).unwrap();
    /// let (started, wait) = mpsc::channel();
    /// let (release, gate) = mpsc::channel::<()>();
    /// let stuck = runtime.spawner().spawn_on(1, async move {
    ///     started.send(()).unwrap();
    ///     let _ = gate.recv();
    /// });
    /// wait.recv().unwrap();
    /// let error = runtime
    ///     .shutdown_timeout(Duration::from_millis(10))
    ///     .unwrap_err();
    /// assert_eq!(error.workers()[0].index(), 1);
    /// # drop((release, stuck));
    /// ```
    pub fn shutdown_timeout(mut self, limit: Duration) -> Result<(), ShutdownTimeout> {
        let deadline = deadline(limit);
        self.stop();
        self.spawner.answer_elsewhere();
        self.finish(deadline)
    }

    /// Close admission and cancel outstanding work without waiting.
    ///
    /// Every worker thread is detached and stops as described for abandoned
    /// workers in [`Self::shutdown_timeout`]. Use this to dispose of a runtime
    /// inside an async task, where the other forms would block a worker.
    pub fn shutdown_background(mut self) {
        self.stop();
        self.spawner.answer_elsewhere();
        self.threads.clear();
    }

    /// Close admission, let accepted tasks finish for at most `grace`, then
    /// cancel the rest and wait at most `limit` for the workers to stop.
    ///
    /// Admission closes for everyone, so a running task cannot start another
    /// one either. Its submission fails with `Closed` and returns the future.
    /// Tasks accepted earlier run even if they have not started yet, and may
    /// still be stolen. The call moves on as soon as all of them are done.
    ///
    /// A task that never ends uses the whole grace period. A blocked poll
    /// can keep its handle pending even after this call returns. A poll in
    /// progress can still finish successfully. To ask tasks to end, cancel a
    /// [`CancellationToken`](crate::sync::CancellationToken) first. For a
    /// server, stop accepting sockets, then notify and join its handlers at
    /// protocol-safe boundaries. This method stops workers; it does not
    /// close your listener or tell peers to disconnect.
    ///
    /// The second phase is [`Self::shutdown_timeout`]. The error and the state
    /// of abandoned workers are the same. This call blocks for at most the sum
    /// of both durations, with the exceptions listed there.
    ///
    /// Neither phase joins shared blocking jobs. See how to
    /// [wait for jobs before shutdown](crate::blocking::spawn#process-and-runtime-exit).
    ///
    /// # Panics
    /// Panics when called on one of this runtime's own workers, whose current
    /// task would wait for itself. The runtime then shuts down as if dropped.
    ///
    /// ```
    /// use ritsu::{coop, LocalExecutor, Runtime};
    /// use std::time::Duration;
    ///
    /// let runtime = Runtime::new(2, 8).unwrap();
    /// let task = runtime.spawn(async {
    ///     coop::yield_now().await;
    ///     42
    /// });
    /// let limit = Duration::from_secs(5);
    /// runtime.shutdown_graceful(limit, limit).unwrap();
    /// assert_eq!(LocalExecutor::new().run_until(task.unwrap()), Ok(42));
    /// ```
    pub fn shutdown_graceful(
        mut self,
        grace: Duration,
        limit: Duration,
    ) -> Result<(), ShutdownTimeout> {
        assert!(
            self.current_worker().is_none(),
            "Runtime::shutdown_graceful called on a worker of the same runtime"
        );
        let end = deadline(grace);
        self.drain(end);
        let end = deadline(limit);
        self.stop();
        self.spawner.answer_elsewhere();
        self.finish(end)
    }

    pub(super) fn current_worker(&self) -> Option<usize> {
        let caller = thread::current().id();
        self.threads.iter().position(|t| t.thread().id() == caller)
    }

    fn finish(&mut self, deadline: Option<Instant>) -> Result<(), ShutdownTimeout> {
        let caller = self.current_worker();
        let running = self.exits.wait(caller, deadline);
        for (id, worker) in self.threads.drain(..).enumerate() {
            if Some(id) != caller && running.iter().all(|r| r.index != id) {
                let _ = worker.join();
            }
        }
        if running.is_empty() {
            Ok(())
        } else {
            Err(ShutdownTimeout(running))
        }
    }

    // Refuse new tasks and wait until none is left. Every return of capacity
    // wakes the oldest waiter. Submitters leave the line once refused, and
    // pass on a wakeup they received, so this waiter hears of the last one.
    fn drain(&self, deadline: Option<Instant>) {
        self.spawner.refuse();
        let bell = Arc::new(Bell::default());
        let waker = Waker::from(bell.clone());
        let mut ticket = Ticket::new(self.spawner.vacancy.clone());
        loop {
            ticket.register(waker.clone());
            if self.spawner.vacated() || !bell.wait(deadline) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_workers_other_than_the_caller_are_waited_for_and_reported() {
        let index = |left: Vec<RunningWorker>| left.iter().map(|w| w.index).collect::<Vec<_>>();
        let exits = Exits::new(3);
        let now = Some(Instant::now());
        assert_eq!(index(exits.wait(None, now)), [0, 1, 2]);
        drop(exits.enter(1));
        assert_eq!(index(exits.wait(None, now)), [0, 2]);
        assert_eq!(index(exits.wait(Some(2), now)), [0]);
        thread::scope(|scope| {
            let late = exits.enter(0);
            let worker = scope.spawn(move || {
                let _late = late;
                std::panic::resume_unwind(Box::new("worker failure"));
            });
            assert!(exits.wait(Some(2), None).is_empty());
            assert!(worker.join().is_err());
        });
    }
}
