//! Process-wide pools for closures, files and DNS. Threads start on demand and leave
//! when idle.
use super::{caught, isolated, Job};
use crate::{
    channel::oneshot,
    primitives::{OwnedPermit, Semaphore},
    JoinError,
};
use std::{
    collections::VecDeque,
    fmt, io,
    num::NonZeroUsize,
    sync::{Arc, Condvar, Mutex, OnceLock},
    thread,
    time::Duration,
};

#[path = "elastic_steps.rs"]
mod steps;
pub(crate) use steps::Class;
use steps::*;

const MAX_THREADS: usize = 512;
const QUEUE: usize = 1024;
const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// Run a blocking closure on the shared pool and wait for its result.
///
/// The pool belongs to the process, not to a runtime, and needs no setup. It
/// works on any executor. A thread starts when no idle one can take the job,
/// up to 512 or the limit given to [`set_max_threads`]. A thread that finds no
/// work for 10 seconds exits.
///
/// Up to 1024 jobs can wait for a thread. Beyond that this future waits for a
/// place first, in arrival order. Use a private [`Pool`](super::Pool) to give
/// a class of work its own limit, or for work that must finish before exit.
///
/// # Errors
/// [`JobError::Panicked`] carries the panic of the closure.
/// [`JobError::NoThread`] means that the pool has no thread and the operating
/// system refused to start one. The closure is then dropped without running.
///
/// # Cancellation
/// Nothing happens before the first poll. Dropping the future before the job
/// has a place drops the closure on the current thread. After that the closure
/// runs to its end regardless, and an unobserved result is dropped on the pool
/// thread.
///
/// # Process and runtime exit
/// Pool threads do not keep the process alive. Returning from `main` ends them,
/// even inside a closure, and jobs still waiting never run. Await every result
/// that matters. Shutting down a [`Runtime`](crate::Runtime) neither waits for
/// this pool nor stops it. Dropping the future after admission does not
/// cancel the job. Keep important jobs outside cancellable handlers and
/// wait for both results before checking either. This wait has its own cost
/// outside the shutdown deadlines.
///
/// ```
/// use ritsu::{blocking, future::join, Runtime};
/// use std::time::Duration;
///
/// let runtime = Runtime::new(1, 4).unwrap();
/// let (a, b) = runtime.block_on(join(blocking::spawn(|| 21), blocking::spawn(|| 42)));
/// assert_eq!((a.unwrap(), b.unwrap()), (21, 42));
/// let limit = Duration::from_secs(1);
/// runtime.shutdown_graceful(limit, limit).unwrap();
/// ```
///
/// # Deadlock
/// Closures that wait for other jobs of this pool can use up its threads.
///
/// ```
/// use ritsu::{blocking, LocalExecutor};
///
/// let sum = LocalExecutor::new()
///     .run_until(blocking::spawn(|| (1..=1000u64).sum::<u64>()))
///     .unwrap();
/// assert_eq!(sum, 500500);
/// ```
pub fn spawn<T, F>(job: F) -> impl std::future::Future<Output = Result<T, JobError>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    spawn_in(Class::General, job)
}

pub(crate) fn spawn_in<T, F>(
    class: Class,
    job: F,
) -> impl std::future::Future<Output = Result<T, JobError>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    // Guard the closure before the first poll and throughout admission.
    // Only the worker takes it. Dropping an unstarted job during unwind
    // cannot replace the caller's panic with a captured destructor panic.
    let mut input = crate::channel::SendInput(Some(job));
    async move { pool(class).run(move || input.take()()).await }
}

/// Change the limit for general closures submitted through [`spawn`].
/// The default is 512. Shared files and DNS have independent limits.
///
/// Raising the limit attempts to start workers for queued jobs, even without
/// a new submission. If the OS refuses, existing workers keep the backlog.
/// After lowering the limit, excess threads finish
/// their job and exit once the queue is empty.
pub fn set_max_threads(limit: NonZeroUsize) {
    pool(Class::General).limit(limit.get());
}

/// Why a job on the shared pool returned no value.
#[derive(Debug)]
#[non_exhaustive]
pub enum JobError {
    /// The closure panicked. [`JoinError::into_panic`] returns the payload.
    Panicked(JoinError),
    /// The closure did not run, because no thread could be started.
    NoThread(io::Error),
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Panicked(error) => write!(f, "blocking {error}"),
            Self::NoThread(error) => write!(f, "cannot start a blocking thread: {error}"),
        }
    }
}

impl std::error::Error for JobError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Panicked(error) => Some(error),
            Self::NoThread(error) => Some(error),
        }
    }
}

/// Keeps the operating system's error. A panic becomes an error of kind
/// `Other` that wraps the [`JoinError`].
impl From<JobError> for io::Error {
    fn from(error: JobError) -> Self {
        match error {
            JobError::Panicked(error) => Self::other(error),
            JobError::NoThread(error) => error,
        }
    }
}

fn pool(class: Class) -> &'static Arc<Elastic> {
    static GENERAL: OnceLock<Arc<Elastic>> = OnceLock::new();
    static FILE: OnceLock<Arc<Elastic>> = OnceLock::new();
    static RESOLVER: OnceLock<Arc<Elastic>> = OnceLock::new();
    let (slot, threads, places) = route(
        class,
        (&GENERAL, MAX_THREADS, QUEUE),
        (&FILE, 32, 256),
        (&RESOLVER, 8, 64),
    );
    slot.get_or_init(|| Elastic::new(threads, places, KEEP_ALIVE))
}

struct Elastic {
    // One permit per place in the queue. A job gives its place up when a
    // thread takes it.
    places: Semaphore,
    state: Mutex<State>,
    work: Condvar,
    keep_alive: Duration,
    #[cfg(test)]
    refuse: std::sync::atomic::AtomicBool,
}

// No user code runs under this lock.
struct State {
    queue: VecDeque<(Job, OwnedPermit)>,
    // Threads without a job, including those still starting.
    idle: usize,
    threads: usize,
    limit: usize,
    started: usize,
}

impl Elastic {
    fn new(limit: usize, queue: usize, keep_alive: Duration) -> Arc<Self> {
        Arc::new(Self {
            places: Semaphore::new(queue),
            state: Mutex::new(State {
                queue: VecDeque::new(),
                idle: 0,
                threads: 0,
                limit,
                started: 0,
            }),
            work: Condvar::new(),
            keep_alive,
            #[cfg(test)]
            refuse: false.into(),
        })
    }

    async fn run<T, F>(self: &Arc<Self>, job: F) -> Result<T, JobError>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let place = self.places.acquire().await;
        let (reply, result) = oneshot::channel();
        let job = Box::new(move || {
            let result = caught(job);
            // A waker, an abandoned value and a panic payload can all unwind.
            let _ = isolated(|| drop(reply.send(result)));
        });
        self.admit(job, place).map_err(JobError::NoThread)?;
        result
            .await
            .expect("an admitted job always replies")
            .map_err(|payload| JobError::Panicked(JoinError::panic(payload)))
    }

    fn admit(self: &Arc<Self>, job: Job, place: OwnedPermit) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        // Every idle thread will take one of the jobs already waiting.
        if needs_worker(state.queue.len(), state.idle, state.threads, state.limit) {
            if let Err(error) = self.start(&mut state) {
                // Any existing thread gets to the job eventually.
                if state.threads == 0 {
                    return Err(error);
                }
            }
        }
        offer_job(&mut state.queue, (job, place));
        drop(state);
        self.work.notify_one();
        Ok(())
    }

    fn start(self: &Arc<Self>, state: &mut State) -> io::Result<()> {
        #[cfg(test)]
        if self.refuse.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let pool = self.clone();
        // Detached. The process does not wait for it.
        thread::Builder::new()
            .name(format!("ritsu-shared-{}", state.started))
            .spawn(move || pool.serve())?;
        state.started = state.started.wrapping_add(1);
        (state.threads, state.idle) = started_counts(state.threads, state.idle);
        Ok(())
    }

    fn serve(&self) {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some((job, place)) = take_job(&mut state.queue) {
                state.idle -= 1;
                drop(state);
                // This can wake a submitter, through a waker of the user.
                let _ = isolated(|| drop(place));
                job();
                state = self.state.lock().unwrap();
                state.idle += 1;
                continue;
            }
            if state.threads > state.limit {
                break;
            }
            // Nobody notices if an idle thread leaves a little later, and many
            // threads wait here.
            let (next, wait) = self.work.wait_timeout(state, self.keep_alive).unwrap();
            state = next;
            // A job can arrive just as the wait ends. Its submitter counted on
            // this thread.
            if timeout_exit(wait.timed_out(), state.queue.is_empty()) {
                break;
            }
        }
        (state.threads, state.idle) = retired_counts(state.threads, state.idle);
    }

    fn limit(self: &Arc<Self>, limit: usize) {
        let mut state = self.state.lock().unwrap();
        state.limit = limit;
        let count = backlog(state.queue.len(), state.idle, state.threads, limit);
        for _ in 0..count {
            if self.start(&mut state).is_err() {
                break;
            }
        }
        drop(state);
        self.work.notify_all();
    }
}

#[cfg(test)]
#[test]
fn independent_work_classes() {
    let general = pool(Class::General);
    let file = pool(Class::File);
    let resolver = pool(Class::Resolver);
    assert!(!Arc::ptr_eq(general, file));
    assert!(!Arc::ptr_eq(general, resolver));
    assert!(!Arc::ptr_eq(file, resolver));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalExecutor;
    use std::{
        pin::pin,
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc, Barrier,
        },
        task::{Context, Waker},
        time::Instant,
    };

    const LONG: Duration = Duration::from_secs(60);

    fn threads(pool: &Elastic) -> usize {
        pool.state.lock().unwrap().threads
    }
    fn settle(pool: &Elastic, count: usize) {
        let end = Instant::now() + LONG;
        while threads(pool) != count {
            assert!(Instant::now() < end, "{} threads left", threads(pool));
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn poll<F: std::future::Future>(future: std::pin::Pin<&mut F>) -> bool {
        future
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    }

    #[test]
    fn it_grows_to_the_limit_reuses_threads_and_shrinks_when_idle() {
        let pool = Elastic::new(4, 16, Duration::from_millis(1));
        assert_eq!(threads(&pool), 0);
        let ex = LocalExecutor::new();
        for _ in 0..3 {
            // No job finishes until all four run at the same time.
            let meet = Arc::new(Barrier::new(4));
            let jobs: Vec<_> = (0..4)
                .map(|_| {
                    let (pool, meet) = (pool.clone(), meet.clone());
                    ex.spawn_local(async move { pool.run(move || meet.wait().is_leader()).await })
                })
                .collect();
            let leaders = ex.run_until(async {
                let mut leaders = 0;
                for job in jobs {
                    leaders += usize::from(job.await.unwrap().unwrap());
                }
                leaders
            });
            assert_eq!(leaders, 1);
            settle(&pool, 0);
        }
        let pool = Elastic::new(4, 16, LONG);
        for _ in 0..32 {
            ex.run_until(pool.run(|| ())).unwrap();
            // The reply precedes the return to idle.
            while pool.state.lock().unwrap().idle == 0 {
                thread::yield_now();
            }
            assert_eq!(threads(&pool), 1);
        }
        // A lower limit retires idle threads at once.
        let meet = Arc::new(Barrier::new(2));
        let other = meet.clone();
        let mut left = pin!(pool.run(move || meet.wait()));
        assert!(!poll(left.as_mut()));
        ex.run_until(pool.run(move || other.wait())).unwrap();
        ex.run_until(left).unwrap();
        assert_eq!(threads(&pool), 2);
        pool.limit(1);
        settle(&pool, 1);
    }

    #[test]
    fn raising_the_limit_services_already_queued_work() {
        let pool = Elastic::new(1, 2, LONG);
        let (release, gate) = mpsc::channel();
        let (started, wait) = mpsc::channel();
        let mut running = pin!(pool.run(move || {
            started.send(()).unwrap();
            gate.recv_timeout(LONG).unwrap();
        }));
        assert!(!poll(running.as_mut()));
        wait.recv_timeout(LONG).unwrap();
        let (done, reply) = mpsc::channel();
        let mut queued = pin!(pool.run(move || done.send(7).unwrap()));
        assert!(!poll(queued.as_mut()));
        pool.limit(4);
        let result = reply.recv_timeout(Duration::from_secs(2));
        let count = threads(&pool);
        release.send(()).unwrap();
        let ex = LocalExecutor::new();
        ex.run_until(running).unwrap();
        ex.run_until(queued).unwrap();
        assert_eq!(result, Ok(7));
        assert_eq!(count, 2);
    }

    #[test]
    fn a_failed_resize_preserves_the_backlog_for_retry() {
        let pool = Elastic::new(1, 1, LONG);
        let (release, gate) = mpsc::channel();
        let (started, wait) = mpsc::channel();
        let mut running = pin!(pool.run(move || {
            started.send(()).unwrap();
            gate.recv_timeout(LONG).unwrap();
        }));
        assert!(!poll(running.as_mut()));
        wait.recv_timeout(LONG).unwrap();
        let mut queued = pin!(pool.run(|| 19));
        assert!(!poll(queued.as_mut()));
        pool.refuse.store(true, Ordering::Relaxed);
        pool.limit(2);
        assert_eq!(threads(&pool), 1);
        assert_eq!(pool.places.available_permits(), 0);
        pool.refuse.store(false, Ordering::Relaxed);
        pool.limit(2);
        let ex = LocalExecutor::new();
        assert_eq!(ex.run_until(queued).unwrap(), 19);
        assert_eq!(pool.places.available_permits(), 1);
        release.send(()).unwrap();
        ex.run_until(running).unwrap();
    }

    #[test]
    fn a_full_queue_makes_submitters_wait_and_the_limit_holds() {
        let pool = Elastic::new(1, 1, LONG);
        let marker = Arc::new(());
        let (release, gate) = mpsc::channel();
        let (started, wait) = mpsc::channel();
        let mut running = pin!(pool.run(move || {
            started.send(()).unwrap();
            gate.recv_timeout(LONG).unwrap();
        }));
        assert!(!poll(running.as_mut()));
        wait.recv_timeout(LONG).unwrap();
        let held = marker.clone();
        let mut queued = pin!(pool.run(move || drop(held)));
        assert!(!poll(queued.as_mut()));
        assert_eq!(pool.places.available_permits(), 0);
        // Dropped without a place, so it never runs.
        let held = marker.clone();
        let mut abandoned = Box::pin(pool.run(move || drop(held)));
        assert!(!poll(abandoned.as_mut()));
        let mut last = pin!(pool.run(|| 7));
        assert!(!poll(last.as_mut()));
        assert_eq!(Arc::strong_count(&marker), 3);
        drop(abandoned);
        assert_eq!(Arc::strong_count(&marker), 2);
        assert_eq!(threads(&pool), 1);
        release.send(()).unwrap();
        let ex = LocalExecutor::new();
        assert_eq!(ex.run_until(last).unwrap(), 7);
        ex.run_until(running).unwrap();
        ex.run_until(queued).unwrap();
        assert_eq!(Arc::strong_count(&marker), 1);
        assert_eq!(pool.places.available_permits(), 1);
    }

    #[test]
    fn a_failed_thread_start_matters_only_without_any_thread() {
        let pool = Elastic::new(2, 4, LONG);
        let ex = LocalExecutor::new();
        let marker = Arc::new(());
        pool.refuse.store(true, Ordering::Relaxed);
        let held = marker.clone();
        let error = ex.run_until(pool.run(move || drop(held))).unwrap_err();
        assert!(matches!(error, JobError::NoThread(_)));
        assert_eq!(io::Error::from(error).kind(), io::ErrorKind::WouldBlock);
        assert_eq!(Arc::strong_count(&marker), 1);
        assert_eq!(pool.places.available_permits(), 4);

        pool.refuse.store(false, Ordering::Relaxed);
        let (release, gate) = mpsc::channel();
        let mut busy = pin!(pool.run(move || gate.recv_timeout(LONG).unwrap()));
        assert!(!poll(busy.as_mut()));
        pool.refuse.store(true, Ordering::Relaxed);
        let mut next = pin!(pool.run(|| 3));
        assert!(!poll(next.as_mut()));
        assert_eq!(threads(&pool), 1);
        release.send(()).unwrap();
        assert_eq!(ex.run_until(next).unwrap(), 3);
        ex.run_until(busy).unwrap();
    }

    // Threads leave after a millisecond, so arrivals keep meeting departures.
    #[test]
    fn jobs_racing_idle_exits_all_run() {
        let pool = Elastic::new(3, 2, Duration::from_micros(50));
        let ran = Arc::new(AtomicUsize::new(0));
        let live = Arc::new(AtomicUsize::new(0));
        let rounds = if cfg!(miri) { 5 } else { 400 };
        thread::scope(|scope| {
            for _ in 0..5 {
                scope.spawn(|| {
                    let ex = LocalExecutor::new();
                    for i in 0..rounds {
                        let (ran, live) = (ran.clone(), live.clone());
                        let job = pool.run(move || {
                            assert!(live.fetch_add(1, Ordering::SeqCst) < 3);
                            ran.fetch_add(1, Ordering::SeqCst);
                            live.fetch_sub(1, Ordering::SeqCst);
                        });
                        ex.run_until(job).unwrap();
                        if i % 7 == 0 {
                            thread::sleep(Duration::from_micros(60));
                        }
                    }
                });
            }
        });
        assert_eq!(ran.load(Ordering::SeqCst), 5 * rounds);
        settle(&pool, 0);
    }
}
