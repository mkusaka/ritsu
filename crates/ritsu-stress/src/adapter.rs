//! The only place that names the task and spawn error types of ritsu. Adjust
//! it when those types change. The suites use the types below.

use ritsu::blocking::{Pool, Rejected, RejectedKind};
use ritsu::oneshot;
use ritsu::runtime::{
    ExperimentalBackend as Backend, JoinError, RemoteTask, RuntimeBuilder, SpawnError,
    SpawnErrorKind, Spawner,
};
use ritsu::{io::IoDriver, LocalExecutor, Runtime};
use std::{any::Any, future::Future, io};

/// A constructor of [`Runtime`] with a name for reports.
pub type Constructor = (&'static str, fn(usize, usize) -> io::Result<Runtime>);

/// The driver for every runtime and local executor of the suites, from
/// RITSU_STRESS_IO. Without it both use their own default.
fn driver() -> Option<IoDriver> {
    match std::env::var("RITSU_STRESS_IO").as_deref() {
        Err(_) => None,
        Ok("thread") => Some(IoDriver::ReactorThread),
        Ok("worker") => Some(IoDriver::Worker),
        Ok(other) => panic!("RITSU_STRESS_IO={other} is not valid"),
    }
}

/// A [`LocalExecutor`] with the selected driver.
pub fn local_executor() -> LocalExecutor {
    let executor = driver().map_or_else(LocalExecutor::new, LocalExecutor::with_io_driver);
    assert_eq!(executor.polls_io(), driver() == Some(IoDriver::Worker));
    executor
}

/// Start workers with one option changed. A new option needs one more entry
/// in [`CONSTRUCTORS`]. The driver applies to all of them.
fn start(
    workers: usize,
    capacity: usize,
    option: impl FnOnce(RuntimeBuilder) -> RuntimeBuilder,
) -> io::Result<Runtime> {
    let mut builder = Runtime::builder().workers(workers).capacity(capacity);
    if let Some(driver) = driver() {
        builder = builder.io_driver(driver);
    }
    let runtime = option(builder).build()?;
    let polling = driver().unwrap_or_default() == IoDriver::Worker;
    assert_eq!(runtime.polling_workers() == workers, polling);
    Ok(runtime)
}

fn embedded(builder: RuntimeBuilder, limit: usize) -> RuntimeBuilder {
    builder
        .work_stealing(true)
        .experimental_backend(Backend::Embedded)
        .max_embedded_size(limit)
}

/// Every worker backend. The embedded one appears with a limit that embeds
/// nothing, some and all of the tasks in these suites.
pub const CONSTRUCTORS: &[Constructor] = &[
    ("new", |w, c| start(w, c, |b| b)),
    ("work_stealing", |w, c| {
        start(w, c, |b| b.work_stealing(true))
    }),
    ("ticket", |w, c| {
        start(w, c, |b| {
            b.work_stealing(true).experimental_backend(Backend::Ticket)
        })
    }),
    ("inline", |w, c| {
        start(w, c, |b| {
            b.work_stealing(true).experimental_backend(Backend::Inline)
        })
    }),
    ("atomic", |w, c| {
        start(w, c, |b| {
            b.work_stealing(true).experimental_backend(Backend::Atomic)
        })
    }),
    ("atomic_slots", |w, c| {
        start(w, c, |b| {
            b.work_stealing(true)
                .experimental_backend(Backend::AtomicSlots)
        })
    }),
    ("embedded(0)", |w, c| start(w, c, |b| embedded(b, 0))),
    ("embedded(256)", |w, c| start(w, c, |b| embedded(b, 256))),
    ("embedded(max)", |w, c| {
        start(w, c, |b| embedded(b, usize::MAX))
    }),
];

pub type Handle<T> = RemoteTask<T>;

/// Why a spawn was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Full,
    Closed,
    InvalidWorker,
}

/// How a task ended.
#[derive(Debug)]
pub enum Outcome<T> {
    Done(T),
    Cancelled,
    Panicked(Box<dyn Any + Send>),
}
impl<T> Outcome<T> {
    /// The value of a task that has no reason to fail.
    pub fn expect(self, message: &str) -> T {
        match self {
            Self::Done(value) => value,
            Self::Cancelled => panic!("{message}: the task was cancelled"),
            Self::Panicked(payload) => std::panic::resume_unwind(payload),
        }
    }
}

/// Where to place a task.
#[derive(Clone, Copy, Debug)]
pub enum Place {
    Any,
    On(usize),
    Prefer(usize),
}

pub fn spawn<F>(spawner: &Spawner, place: Place, future: F) -> Result<Handle<F::Output>, Refused>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    try_spawn(spawner, place, future).map_err(|(reason, _)| reason)
}

/// Like [`spawn`], but a refusal returns the future.
pub fn try_spawn<F>(
    spawner: &Spawner,
    place: Place,
    future: F,
) -> Result<Handle<F::Output>, (Refused, F)>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let result = match place {
        Place::Any => spawner.spawn(future),
        Place::On(worker) => spawner.spawn_on(worker, future),
        Place::Prefer(worker) => spawner.spawn_preferred(worker, future),
    };
    result.map_err(rejected_future)
}

/// Split a spawn error of any endpoint.
pub fn rejected_future<F>(error: SpawnError<F>) -> (Refused, F) {
    (refused(error.kind()), error.into_inner())
}

pub fn refused(kind: SpawnErrorKind) -> Refused {
    match kind {
        SpawnErrorKind::Full => Refused::Full,
        SpawnErrorKind::Closed => Refused::Closed,
        SpawnErrorKind::InvalidWorker => Refused::InvalidWorker,
    }
}

pub fn outcome<T>(result: Result<T, JoinError>) -> Outcome<T> {
    match result {
        Ok(value) => Outcome::Done(value),
        Err(error) => {
            assert_ne!(error.is_panic(), error.is_cancelled());
            let panicked = error.is_panic();
            match error.try_into_panic() {
                Ok(payload) => {
                    assert!(panicked);
                    Outcome::Panicked(payload)
                }
                Err(error) => {
                    assert!(!panicked && error.is_cancelled());
                    Outcome::Cancelled
                }
            }
        }
    }
}

pub async fn join<T: Send + 'static>(handle: Handle<T>) -> Outcome<T> {
    outcome(handle.await)
}

/// Spawn and retry while the workers are full, without `spawn_wait`. The
/// future is built again for each attempt.
pub async fn admit<F>(spawner: &Spawner, mut make: impl FnMut() -> F) -> Handle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    loop {
        match spawn(spawner, Place::Any, make()) {
            Ok(handle) => return handle,
            Err(Refused::Full) => ritsu::coop::yield_now().await,
            Err(error) => panic!("spawn failed with {error:?}"),
        }
    }
}

fn rejected<F>(error: Rejected<F>) -> Refused {
    match error.kind() {
        RejectedKind::Full => Refused::Full,
        RejectedKind::Closed => Refused::Closed,
    }
}

/// Queue a job on a blocking pool. A refused job is dropped.
pub fn submit<T: Send + 'static>(
    pool: &Pool,
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<oneshot::Receiver<T>, Refused> {
    pool.submit(job).map_err(rejected)
}

pub async fn submit_wait<T: Send + 'static>(
    pool: &Pool,
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<oneshot::Receiver<T>, Refused> {
    pool.submit_wait(job).await.map_err(rejected)
}
