//! A child of a supervisor that runs as a task. It works with any kind of handle, so the task
//! core in `ritsu-core-proto` uses it too.
use crate::{
    future::{either, Either},
    sync::CancellationToken,
};
use std::{any::Any, future::Future, panic::resume_unwind};

/// The handle of a task that can be aborted and still awaited.
pub trait Abortable: Future + Unpin {
    /// Ask for the end of the task.
    fn abort(&self);
}

/// Wait for a child. After `aborted` is cancelled, abort it and wait until it is gone.
/// `into_panic` takes the payload out of the error of a task that panicked.
pub async fn watch<E, J, H>(
    mut task: H,
    aborted: &CancellationToken,
    into_panic: fn(J) -> Result<Box<dyn Any + Send>, J>,
) -> Result<(), E>
where
    E: From<J>,
    H: Abortable<Output = Result<Result<(), E>, J>>,
{
    let result = match either(&mut task, aborted.cancelled()).await {
        Either::Left(result) => result,
        Either::Right(()) => {
            task.abort();
            task.await
        }
    };
    match result.map_err(into_panic) {
        Ok(result) => result,
        // Caught and reported by the supervisor. This runs no panic hook.
        Err(Ok(payload)) => resume_unwind(payload),
        Err(Err(cancelled)) => Err(cancelled.into()),
    }
}
