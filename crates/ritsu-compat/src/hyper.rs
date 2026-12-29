//! hyper 1.x runtime traits: I/O, timer and executor.
use crate::Compat;
use hyper::rt::{Executor, Read, ReadBufCursor, Sleep, Timer, Write};
use ritsu::{
    io::{lend, PollRead, PollWrite, MOST_LENT},
    runtime::{RemoteTask, Spawner},
};
use std::{
    collections::{hash_map::Entry as Slot, HashMap},
    fmt,
    future::Future,
    io::{self, IoSlice},
    pin::Pin,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, Weak,
    },
    task::{ready, Context, Poll},
    time::{Duration, Instant},
};

include!("entry_steps.rs");
macro_rules! native_entry {
    ($($item:item)*) => { $($item)* };
}
entry_steps!(native_entry);

/// How much memory the next read may use. A thread clears all of it afterwards,
/// so small messages must not pay for a large download.
#[derive(Debug)]
pub(crate) struct Offer(usize);

impl Offer {
    const FIRST: usize = 8 * 1024;

    /// Double while reads fill it. Start again after one that needs little.
    fn record(&mut self, offered: usize, count: usize) {
        if count == self.0 {
            self.0 = MOST_LENT.min(2 * self.0);
        } else if count < offered / 4 {
            self.0 = Self::FIRST;
        }
    }

    /// A task may poll again and again without input, such as for its writes.
    fn waited(&mut self) {
        self.0 = Self::FIRST.max(self.0 / 2);
    }
}

impl Default for Offer {
    fn default() -> Self {
        Self(Self::FIRST)
    }
}

impl<T: PollRead + Unpin> Read for Compat<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut dst: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        // Filling the cursor directly needs unsafe code. Copy instead, and
        // never read more than fits, so no data stays behind.
        let offered = dst.remaining().min(this.offer.0);
        let result = lend(offered, |free| {
            let count = ready!(this.inner.poll_read(&mut this.state, cx, free))?;
            let bytes = free.get(..count).ok_or(io::ErrorKind::InvalidData)?;
            dst.put_slice(bytes);
            Poll::Ready(io::Result::Ok(count))
        });
        if result.is_pending() {
            this.offer.waited();
        }
        this.offer.record(offered, ready!(result)?);
        Poll::Ready(Ok(()))
    }
}

impl<T: PollWrite + Unpin> Write for Compat<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.inner.poll_write(&mut this.state, cx, src)
    }
    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.inner.poll_write_vectored(&mut this.state, cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.inner.poll_flush(&mut this.state, cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.inner.poll_close_write(&mut this.state, cx)
    }
}

/// hyper timer backed by [ritsu::time::Timer]. It works on any executor. Where a
/// sleep waits depends on the thread that polls it, as for any Ritsu timer.
/// Dropping a sleep cancels it.
#[derive(Clone, Copy, Debug, Default)]
pub struct HyperTimer;

struct TimerSleep {
    timer: ritsu::time::Timer,
    // A Ritsu timer is pending again after it fires. hyper may poll a
    // finished sleep more than once.
    fired: bool,
}
impl Future for TimerSleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if !self.fired {
            ready!(Pin::new(&mut self.timer).poll(cx));
            self.fired = true;
        }
        Poll::Ready(())
    }
}
impl Sleep for TimerSleep {}

fn sleep(timer: ritsu::time::Timer) -> Pin<Box<dyn Sleep>> {
    Box::pin(TimerSleep {
        timer,
        fired: false,
    })
}

impl Timer for HyperTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        sleep(ritsu::time::Timer::after(duration))
    }
    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        sleep(ritsu::time::Timer::at(deadline))
    }
    fn reset(&self, current: &mut Pin<Box<dyn Sleep>>, deadline: Instant) {
        if let Some(sleep) = current.as_mut().downcast_mut_pin::<TimerSleep>() {
            let sleep = sleep.get_mut();
            sleep.timer.set_at(deadline);
            sleep.fired = false;
        } else {
            *current = self.sleep_until(deadline);
        }
    }
}

/// hyper executor that runs connection tasks on Ritsu workers.
///
/// The executor owns its tasks. Dropping the last clone cancels the ones
/// still running, so keep a clone while connections are served. A task that
/// holds a clone itself, such as an HTTP/2 connection, keeps the executor and
/// its tasks alive until it finishes or the runtime stops. hyper cannot
/// observe a rejected task. If the runtime is full or closed, or task IDs are exhausted, the future is
/// dropped, which closes its connection or stream, and
/// [rejected](Self::rejected) grows by one.
#[derive(Clone)]
pub struct HyperExecutor {
    spawner: Spawner,
    worker: Option<usize>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    next: AtomicU64,
    rejected: AtomicU64,
    active: AtomicUsize,
    // First arrival leaves a handle (publisher) or None (early retirement).
    tasks: Mutex<HashMap<u64, Option<RemoteTask<()>>>>,
    #[cfg(test)]
    locks: AtomicUsize,
}

impl Shared {
    fn tasks(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Option<RemoteTask<()>>>> {
        let tasks = self.tasks.lock().unwrap();
        #[cfg(test)]
        self.locks.fetch_add(1, Ordering::Relaxed);
        tasks
    }
}

// Even if dropping a refused future unwinds, pair its retirement with a
// publication. The borrow keeps Shared alive until the handle has an owner.
struct Publication<'a> {
    shared: &'a Shared,
    id: u64,
    task: Option<RemoteTask<()>>,
}

impl Drop for Publication<'_> {
    fn drop(&mut self) {
        let mut tasks = self.shared.tasks();
        let slot = match tasks.entry(self.id) {
            Slot::Vacant(entry) => Some(entry.insert(None)),
            Slot::Occupied(entry) => {
                debug_assert!(entry.get().is_none());
                entry.remove();
                None
            }
        };
        let finished = self.task.take().and_then(|task| publish_task(slot, task));
        drop(tasks);
        drop(finished);
    }
}

impl fmt::Debug for HyperExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HyperExecutor")
            .field("active", &self.active())
            .field("rejected", &self.rejected())
            .finish()
    }
}

impl HyperExecutor {
    /// Run tasks through this spawner.
    pub fn new(spawner: Spawner) -> Self {
        Self {
            spawner,
            worker: None,
            shared: Arc::default(),
        }
    }

    /// Run all tasks on the worker with this index, counted from zero.
    ///
    /// hyper hands each piece of a body from the task of the connection to the
    /// one that consumes it. On two workers, each piece can wake a thread. For
    /// one large download, spawn the consumer with
    /// [`spawn_on`](Spawner::spawn_on) for the same worker.
    ///
    /// The connection and all of its streams then have one worker. Do not use
    /// this for many large streams at once, or for handlers that compute. This
    /// may become unnecessary once a spawn stays on its worker by itself. A
    /// worker that does not exist rejects every task.
    pub fn on_worker(spawner: Spawner, worker: usize) -> Self {
        Self {
            worker: Some(worker),
            ..Self::new(spawner)
        }
    }

    /// Number of tasks that have not finished yet.
    pub fn active(&self) -> usize {
        self.shared.active.load(Ordering::SeqCst)
    }

    /// Number of tasks dropped because the runtime did not admit them.
    pub fn rejected(&self) -> u64 {
        self.shared.rejected.load(Ordering::Relaxed)
    }

    // The only use of the spawner. None means that it refused the future.
    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) -> Option<RemoteTask<()>> {
        match self.worker {
            Some(worker) => self.spawner.spawn_on(worker, future).ok(),
            None => self.spawner.spawn(future).ok(),
        }
    }
}

impl<F> Executor<F> for HyperExecutor
where
    F: Future + Send + 'static,
    F::Output: Send,
{
    fn execute(&self, future: F) {
        // Reusing a live ID could drop its task under the registry lock.
        let Ok(id) =
            self.shared
                .next
                .try_update(Ordering::Relaxed, Ordering::Relaxed, next_task_id)
        else {
            self.shared.rejected.fetch_add(1, Ordering::Relaxed);
            return;
        };
        self.shared.active.fetch_add(1, Ordering::SeqCst);
        let mut publication = Publication {
            shared: &self.shared,
            id,
            task: None,
        };
        // The task must not own the executor, or it could never be dropped.
        let entry = Entry {
            id,
            shared: Arc::downgrade(&self.shared),
        };
        publication.task = self.spawn(async move {
            let _entry = entry;
            future.await;
        });
        if publication.task.is_none() {
            self.shared.rejected.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Retire the handle or mark the ID for a publisher that has not arrived yet.
struct Entry {
    id: u64,
    shared: Weak<Shared>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            let mut tasks = shared.tasks();
            let task = retire_task(&mut tasks, self.id);
            if task.is_none() {
                reserve_task(&mut tasks, self.id);
            }
            shared.active.fetch_sub(1, Ordering::SeqCst);
            drop(tasks);
            // Dropping the handle can call a waker. Do it without the lock.
            drop(task);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offer_grows_with_full_reads_and_starts_again_after_a_small_one() {
        let mut offer = Offer::default();
        for expected in [16, 32, 64, 128, 256, 256] {
            offer.record(offer.0, offer.0);
            assert_eq!(offer.0, expected * 1024);
        }
        // Half full, or full of the little that hyper had room for.
        offer.record(offer.0, offer.0 / 2);
        offer.record(100, 100);
        assert_eq!(offer.0, 256 * 1024);
        offer.waited();
        assert_eq!(offer.0, 128 * 1024);
        offer.record(offer.0, 100);
        assert_eq!(offer.0, Offer::FIRST);
        offer.waited();
        assert_eq!(offer.0, Offer::FIRST);
    }

    #[test]
    fn two_table_locks_per_stream_even_on_poll_panic() {
        let runtime = ritsu::Runtime::new(1, 4).unwrap();
        let executor = HyperExecutor::new(runtime.spawner());
        for panic in [false, true] {
            let (sent, observed) = std::sync::mpsc::channel();
            let view = executor.clone();
            executor.execute(async move {
                sent.send(view.active()).unwrap();
                assert!(!panic);
            });
            // A later job on the same worker runs after the first poll.
            runtime.block_on(runtime.spawn(async {}).unwrap()).unwrap();
            assert_eq!(observed.try_recv().unwrap(), 1);
            assert_eq!((executor.active(), executor.rejected()), (0, 0));
            assert_eq!(executor.shared.locks.swap(0, Ordering::Relaxed), 2);
            assert!(executor.shared.tasks.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn retirement_before_publication_returns_the_handle() {
        let runtime = ritsu::Runtime::new(1, 1).unwrap();
        let shared = Arc::new(Shared::default());
        shared.active.store(1, Ordering::SeqCst);
        let entry = Entry {
            id: 0,
            shared: Arc::downgrade(&shared),
        };
        let (sent, done) = std::sync::mpsc::channel();
        let task = runtime
            .spawn(async move {
                drop(entry);
                sent.send(()).unwrap();
            })
            .unwrap();
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(shared.active.load(Ordering::SeqCst), 0);
        assert!(matches!(shared.tasks.lock().unwrap().get(&0), Some(None)));
        drop(Publication {
            shared: &shared,
            id: 0,
            task: Some(task),
        });
        assert!(shared.tasks.lock().unwrap().is_empty());
        assert_eq!(shared.locks.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn full_runtime_rejection_unwind_and_shutdown_leave_no_entries() {
        struct Fail;
        impl Drop for Fail {
            fn drop(&mut self) {
                panic!("rejected future");
            }
        }
        let runtime = ritsu::Runtime::new(1, 1).unwrap();
        let executor = HyperExecutor::new(runtime.spawner());
        executor.execute(std::future::pending::<()>());
        executor.execute(async {});
        assert_eq!((executor.active(), executor.rejected()), (1, 1));
        let fail = Fail;
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            executor.execute(async move { drop(fail) });
        }))
        .is_err());
        assert_eq!(executor.active(), 1);
        assert_eq!(executor.shared.tasks.lock().unwrap().len(), 1);
        drop(runtime);
        assert_eq!(executor.active(), 0);
        assert!(executor.shared.tasks.lock().unwrap().is_empty());
    }

    #[test]
    fn tasks_stay_on_the_chosen_worker() {
        let runtime = ritsu::Runtime::new(2, 8).unwrap();
        let executors = [0, 1].map(|worker| {
            let executor = HyperExecutor::on_worker(runtime.spawner(), worker);
            for _ in 0..3 {
                executor.execute(std::future::pending::<()>());
            }
            assert_eq!(runtime.spawner().outstanding_on(worker), Some(3));
            assert_eq!(
                runtime.spawner().outstanding_on(1 - worker),
                Some(3 * worker)
            );
            executor
        });
        drop(executors);
        let executor = HyperExecutor::on_worker(runtime.spawner(), 2);
        executor.execute(async { panic!("there is no such worker") });
        assert_eq!((executor.active(), executor.rejected()), (0, 1));
    }

    #[test]
    fn exhausted_ids_preserve_live_tasks() {
        let runtime = ritsu::Runtime::new(1, 4).unwrap();
        let executor = HyperExecutor::new(runtime.spawner());
        executor.execute(std::future::pending::<()>());
        executor.shared.next.store(u64::MAX - 1, Ordering::Relaxed);
        executor.execute(std::future::pending::<()>());
        executor.execute(async { panic!("exhausted submission must not run") });
        executor.execute(async { panic!("IDs must not restart at zero") });
        assert_eq!(executor.active(), 2);
        assert_eq!(executor.rejected(), 2);
        assert!(executor.shared.tasks.lock().unwrap().contains_key(&0));
    }
}
