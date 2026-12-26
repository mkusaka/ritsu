//! The only place that names the task and spawn error types of ritsu. Adjust
//! it when those types change. The suites use the types below.

use ritsu::blocking::{Pool, Rejected, RejectedKind};
use ritsu::oneshot;
use ritsu::runtime::{ExperimentalBackend as Backend, RemoteTask, SpawnErrorKind, Spawner};
use ritsu::Runtime;
use std::{future::Future, io};

/// A constructor of [`Runtime`] with a name for reports.
pub type Constructor = (&'static str, fn(usize, usize) -> io::Result<Runtime>);

fn start(workers: usize, capacity: usize, backend: Backend, limit: usize) -> io::Result<Runtime> {
    Runtime::builder()
        .workers(workers)
        .capacity(capacity)
        .work_stealing(true)
        .experimental_backend(backend)
        .max_embedded_size(limit)
        .build()
}

/// Every worker backend. The embedded one appears with a limit that embeds
/// nothing, some and all of the tasks in these suites.
pub const CONSTRUCTORS: &[Constructor] = &[
    ("new", Runtime::new),
    ("work_stealing", Runtime::with_work_stealing),
    ("ticket", |w, c| start(w, c, Backend::Ticket, 0)),
    ("inline", |w, c| start(w, c, Backend::Inline, 0)),
    ("atomic", |w, c| start(w, c, Backend::Atomic, 0)),
    ("atomic_slots", |w, c| start(w, c, Backend::AtomicSlots, 0)),
    ("embedded(0)", |w, c| start(w, c, Backend::Embedded, 0)),
    ("embedded(256)", |w, c| start(w, c, Backend::Embedded, 256)),
    ("embedded(max)", |w, c| {
        start(w, c, Backend::Embedded, usize::MAX)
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

/// How a task ended. Panics and cancellation are not distinguished yet.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    Done(T),
    Stopped,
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
    let result = match place {
        Place::Any => spawner.spawn(future),
        Place::On(worker) => spawner.spawn_on(worker, future),
        Place::Prefer(worker) => spawner.spawn_preferred(worker, future),
    };
    result.map_err(|error| refused(error.kind()))
}

pub fn refused(kind: SpawnErrorKind) -> Refused {
    match kind {
        SpawnErrorKind::Full => Refused::Full,
        SpawnErrorKind::Closed => Refused::Closed,
        SpawnErrorKind::InvalidWorker => Refused::InvalidWorker,
    }
}

pub fn outcome<T, E>(result: Result<T, E>) -> Outcome<T> {
    result.map_or(Outcome::Stopped, Outcome::Done)
}

pub async fn join<T: Send + 'static>(handle: Handle<T>) -> Outcome<T> {
    outcome(handle.await)
}

/// Spawn and retry while the workers are full. The future is built again for
/// each attempt, because a refused spawn drops it.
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
