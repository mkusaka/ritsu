//! The only place that names the task and spawn error types of ritsu. Adjust
//! it when those types change. The suites use the types below.

use ritsu::blocking::{Pool, Rejected};
use ritsu::oneshot;
use ritsu::runtime::{RemoteTask, SpawnError, Spawner};
use ritsu::Runtime;
use std::{future::Future, io};

/// A constructor of [`Runtime`] with a name for reports.
pub type Constructor = (&'static str, fn(usize, usize) -> io::Result<Runtime>);

/// Every public way to start workers. Bounded wakes appear with a limit that
/// embeds nothing, some and all of the tasks in these suites.
pub const CONSTRUCTORS: &[Constructor] = &[
    ("new", Runtime::new),
    ("with_work_stealing", Runtime::with_work_stealing),
    ("with_ticket_stealing", Runtime::with_ticket_stealing),
    ("with_inline_tasks", Runtime::with_inline_tasks),
    ("with_atomic_stealing", Runtime::with_atomic_stealing),
    ("with_atomic_slots", Runtime::with_atomic_slots),
    ("with_embedded_wakes", Runtime::with_embedded_wakes),
    ("with_bounded_wakes(0)", |w, c| {
        Runtime::with_bounded_wakes(w, c, 0)
    }),
    ("with_bounded_wakes(256)", |w, c| {
        Runtime::with_bounded_wakes(w, c, 256)
    }),
    ("with_bounded_wakes(max)", |w, c| {
        Runtime::with_bounded_wakes(w, c, usize::MAX)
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
    result.map_err(refused)
}

pub fn refused(error: SpawnError) -> Refused {
    match error {
        SpawnError::Full => Refused::Full,
        SpawnError::Closed => Refused::Closed,
        SpawnError::InvalidWorker => Refused::InvalidWorker,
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

fn rejected(error: Rejected) -> Refused {
    match error {
        Rejected::Full => Refused::Full,
        Rejected::Closed => Refused::Closed,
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
