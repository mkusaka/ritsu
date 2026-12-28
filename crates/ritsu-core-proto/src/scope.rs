//! Limits for one client: live tasks, bytes and blocking jobs. The application opens a scope
//! for each client, because the runtime cannot know who one is.
//!
//! - A task holds its place from before its spawn to the destruction of its future. What it
//!   spawns belongs to the same scope, on whatever worker it runs, also from a `block_on` inside
//!   it and also after its handle was detached.
//! - Whoever waits for room is served in strict order, see [`crate::room`].
//! - Without a limit a spawn never fails and never waits, and it costs a test of a pointer.
//!   A limit that is not set costs nothing either.
//!
//! **What a scope does not cover:**
//!
//! - A thread that a task starts itself, and a closure on the threads for blocking work. They have
//!   no scope unless the code passes the [`Scope`] on and spawns with it.
//! - Memory that nobody charges, and time.
//! - Code that means harm. Whoever has a [`Spawner`] can open another scope. The limits are for
//!   clients whose requests our own code serves.
//!
//! **A future that waits for room has to be polled or dropped.** Once it was woken, it has its place
//! or its bytes. If a `select!` with a long branch only keeps it, others wait for them.
//!
//! **A wait for room can last forever** if those who have the room wait for the caller. A task that
//! waits in its own scope keeps its place meanwhile, so leave room for the children of as many tasks
//! as may spawn at once.
use crate::{
    base::blocking,
    room::{NoRoom, Room},
    runtime::{current_limit, Spawner},
    task::{Handle, JoinError},
};
use std::{future::Future, sync::Arc};

/// How much a [`Scope`] may have at a time. None is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Live tasks.
    pub tasks: Option<usize>,
    /// Bytes that somebody charges with [`Scope::charge`].
    pub bytes: Option<usize>,
    /// Blocking jobs that wait or run.
    pub jobs: Option<usize>,
}

pub(crate) struct Limit {
    tasks: Option<Arc<Room>>,
    bytes: Option<Arc<Room>>,
    jobs: Option<Arc<Room>>,
}

impl Limit {
    /// Take the place of one task, without waiting.
    pub(crate) fn take(&self) -> bool {
        self.tasks.as_ref().is_none_or(|room| room.try_take(1))
    }

    /// The task has ended.
    pub(crate) fn give_back(&self) {
        if let Some(room) = &self.tasks {
            room.give_back(1);
        }
    }
}

/// Tasks, bytes and jobs that share their limits. A clone is the same scope. Dropping it does
/// nothing, and its tasks go on.
#[derive(Clone)]
pub struct Scope {
    spawner: Spawner,
    limit: Arc<Limit>,
}

/// The scope was full or closed. The future comes back and was never polled.
pub struct Rejected<F>(pub F);

impl<F> std::fmt::Debug for Rejected<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rejected")
    }
}

impl Scope {
    /// A scope whose tasks start with this spawner.
    pub fn new(spawner: Spawner, limits: Limits) -> Self {
        let room = |most: Option<usize>| most.map(|most| Arc::new(Room::new(most)));
        let limit = Limit {
            tasks: room(limits.tasks),
            bytes: room(limits.bytes),
            jobs: room(limits.jobs),
        };
        Self {
            spawner,
            limit: Arc::new(limit),
        }
    }

    /// The scope of the running task. Code that keeps bytes for a client charges them here.
    pub fn current() -> Option<Self> {
        let limit = current_limit()?;
        Some(Self {
            spawner: Spawner::current()?,
            limit,
        })
    }

    /// Start a task, or return the future if the scope is full or closed, or if others wait
    /// for room that is not there yet.
    pub fn try_spawn<F>(&self, future: F) -> Result<Handle<F::Output>, Rejected<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        match self.limit.take() {
            true => Ok(self.spawner.spawn_charged(future, self.limit.clone())),
            false => Err(Rejected(future)),
        }
    }

    /// Wait for the place of one task, before its future is built. Dropping the wait leaves the
    /// line, and a place that it was given goes to the next one.
    pub async fn reserve(&self) -> Result<Permit, NoRoom> {
        wait(&self.limit.tasks, 1).await?;
        Ok(Permit(Some(self.clone())))
    }

    /// Start a task as soon as there is room. If the scope is closed, the future comes back.
    ///
    /// Dropping the wait drops the future, which was not polled.
    // An async function would store the future twice.
    #[allow(clippy::manual_async_fn)]
    pub fn spawn_wait<F>(
        &self,
        future: F,
    ) -> impl Future<Output = Result<Handle<F::Output>, Rejected<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        async move {
            match self.reserve().await {
                Ok(permit) => Ok(permit.spawn(future)),
                Err(_) => Err(Rejected(future)),
            }
        }
    }

    /// Wait until this many bytes are free and take them. Do that before the memory is
    /// allocated, and drop the result when it is gone.
    ///
    /// # Errors
    /// More than the limit can never be free, so that fails at once.
    pub async fn charge(&self, bytes: usize) -> Result<Charge, NoRoom> {
        wait(&self.limit.bytes, bytes).await?;
        Ok(self.charged(bytes))
    }

    /// Take the bytes now, or return None if they are not free or others wait for more than
    /// there is.
    pub fn try_charge(&self, bytes: usize) -> Option<Charge> {
        let room = self.limit.bytes.as_ref();
        room.is_none_or(|room| room.try_take(bytes))
            .then(|| self.charged(bytes))
    }

    fn charged(&self, bytes: usize) -> Charge {
        Charge {
            room: self.limit.bytes.clone(),
            bytes,
        }
    }

    /// Run a closure on the threads for blocking work as soon as the scope has room for a job.
    ///
    /// Dropping the wait before that drops the closure. Afterwards the closure runs to its end,
    /// and its place is free only then, also if nobody waits for it any more.
    pub async fn block<T, F>(&self, job: F) -> Result<T, BlockError>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        wait(&self.limit.jobs, 1)
            .await
            .map_err(BlockError::NoRoom)?;
        let place = Charge {
            room: self.limit.jobs.clone(),
            bytes: 1,
        };
        blocking::spawn(move || {
            // Dropped after the closure and what it owns, also if it panics or never runs.
            let _place = place;
            job()
        })
        .await
        .map_err(BlockError::Job)
    }

    /// Admit nothing any more. Whoever waits for room gets an error. Tasks, bytes and jobs that
    /// were admitted stay, and a spawn inside of them ends with [`JoinError::Full`]. This does
    /// nothing for a limit that is not set.
    pub fn close(&self) {
        let Limit { tasks, bytes, jobs } = &*self.limit;
        for room in [tasks, bytes, jobs].into_iter().flatten() {
            room.close();
        }
    }

    /// What is in use now, where there is a limit.
    pub fn used(&self) -> Limits {
        let used = |room: &Option<Arc<Room>>| room.as_ref().map(|room| room.used());
        Limits {
            tasks: used(&self.limit.tasks),
            bytes: used(&self.limit.bytes),
            jobs: used(&self.limit.jobs),
        }
    }
}

async fn wait(room: &Option<Arc<Room>>, units: usize) -> Result<(), NoRoom> {
    match room {
        Some(room) => room.take(units).await,
        None => Ok(()),
    }
}

/// The place of one task that was not started yet. Dropping it gives the place back.
#[must_use = "dropping it gives the place back"]
pub struct Permit(Option<Scope>);

impl Permit {
    /// Start the task. This cannot fail. After the end of the runtime the task is cancelled.
    pub fn spawn<F>(mut self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let Scope { spawner, limit } = self.0.take().expect("spawned once");
        spawner.spawn_charged(future, limit)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(scope) = &self.0 {
            scope.limit.give_back();
        }
    }
}

/// Bytes that a scope has given out. Dropping it gives them back.
#[must_use = "dropping it gives the bytes back"]
pub struct Charge {
    room: Option<Arc<Room>>,
    bytes: usize,
}

impl Charge {
    /// How many.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        if let Some(room) = &self.room {
            room.give_back(self.bytes);
        }
    }
}

/// Why [`Scope::block`] returned no value.
#[derive(Debug)]
pub enum BlockError {
    /// The scope has no room for jobs. The closure was dropped.
    NoRoom(NoRoom),
    /// The closure panicked, or no thread could be started.
    Job(blocking::JobError),
}

impl std::fmt::Display for BlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRoom(error) => error.fmt(f),
            Self::Job(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BlockError {}

impl Spawner {
    /// Start a task as soon as the scope of the running task has room. Without a limit this
    /// starts it with the first poll. If the scope is closed, the result is that of a task
    /// which never started, [`JoinError::Full`].
    ///
    /// Dropping the wait drops the future, which was not polled.
    // An async function would store the future twice. The result is a handle that nobody awaited.
    #[allow(clippy::manual_async_fn, clippy::async_yields_async)]
    pub fn spawn_wait<F>(&self, future: F) -> impl Future<Output = Handle<F::Output>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        async move {
            let Some(limit) = current_limit() else {
                return self.spawn(future);
            };
            let scope = Scope {
                spawner: self.clone(),
                limit,
            };
            match scope.reserve().await {
                Ok(permit) => permit.spawn(future),
                Err(_) => Handle::refused(JoinError::Full),
            }
        }
    }
}
