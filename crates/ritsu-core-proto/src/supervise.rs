//! Children of a supervisor as tasks of this core. The supervisor itself is that of `ritsu`,
//! because it only needs futures and a clock.
use crate::{
    base::{watch, Abortable, Cancelled, Clock},
    runtime::Spawner,
    source::{sleep, Sleep},
    sys::time::now,
    task::{Handle, JoinError},
};
use std::{
    future::Future,
    time::{Duration, Instant},
};

pub use crate::base::{
    CancellationToken, ChildId, ChildSpec, Failure, Reason, Report, Restart, Supervisor,
    SupervisorClosed, SupervisorHandle,
};

impl From<Cancelled> for JoinError {
    fn from(_: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl<T: Send + 'static> Abortable for Handle<T> {
    fn abort(&self) {
        Handle::abort(self);
    }
}

/// Add a child whose runs are tasks of a runtime, as `SupervisorHandle::add_spawned` of `ritsu`
/// does for the present core.
///
/// A panic is reported as [`Failure::Panic`]. If the runtime ends, the run fails with an error
/// made from [`JoinError`]. A run that exceeds [`ChildSpec::grace`] is aborted, and the next
/// run starts after its task was destroyed, so two runs never overlap. Dropping the supervisor
/// cancels the task without waiting. `start` is called by the supervisor, not in the task.
pub fn add_spawned<S, F, E>(
    supervisor: &SupervisorHandle<E>,
    spec: ChildSpec,
    spawner: &Spawner,
    mut start: S,
) -> Result<ChildId, SupervisorClosed>
where
    S: FnMut(CancellationToken) -> F + Send + 'static,
    F: Future<Output = Result<(), E>> + Send + 'static,
    E: From<JoinError> + Send + 'static,
{
    let spawner = spawner.clone();
    supervisor.add_abortable(spec, move |stop| {
        let aborted = CancellationToken::new();
        let (abort, spawner, child) = (aborted.clone(), spawner.clone(), start(stop));
        let run = async move {
            let task = spawner.spawn(child);
            watch(task, &aborted, JoinError::try_into_panic).await
        };
        (run, move || {
            abort.cancel();
        })
    })
}

/// The clock of the operating system with the timers of this core, for
/// [`Supervisor::with_clock`]. Its waits need a runtime.
#[derive(Clone, Debug)]
pub struct Monotonic(Instant);

impl Default for Monotonic {
    /// The origin is now.
    fn default() -> Self {
        Self(now())
    }
}

impl Clock for Monotonic {
    type Sleep = Sleep;
    fn now(&self) -> Duration {
        now().saturating_duration_since(self.0)
    }
    fn sleep_until(&self, deadline: Duration) -> Sleep {
        /// An `Instant` cannot be arbitrarily late.
        const CENTURY: Duration = Duration::from_secs(100 * 365 * 86_400);
        sleep(deadline.saturating_sub(self.now()).min(CENTURY))
    }
}
