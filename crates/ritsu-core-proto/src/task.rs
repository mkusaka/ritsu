//! One allocation for a task: its word, its future or output, and the waker of its
//! handle.
//!
//! Who may touch the future, the output and the waker is a matter of types, see
//! [`rights`]. This file has one unsafe operation, the projection of the pin. It relies on
//! this:
//!
//! - The future is created inside the allocation. It is only reached through `Pin`, and
//!   dropped in place before its memory gets another value.
//! - Nobody makes a shared reference to it, not even to read a field beside it. That
//!   would end the borrows that the future keeps into itself.
//!
//! What Verus proves is the exclusive access. Pinning, aliasing, unwinding and leaks are
//! checked by Miri and by review.
mod cell;
mod rights;
mod word;
use cell::Owned;
use rights::{Cells, Finished, Running, Side};
use std::{
    any::Any,
    fmt,
    future::Future,
    mem,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    pin::Pin,
    // A waker needs this Arc in every build.
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

/// Why a task has no output.
pub enum JoinError {
    /// It was cancelled before it finished.
    Cancelled,
    /// Its poll or its destructor panicked with this payload.
    Panicked(Box<dyn Any + Send>),
    /// Its scope was full, so it never started.
    Full,
}

impl fmt::Debug for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "Cancelled",
            Self::Panicked(_) => "Panicked",
            Self::Full => "Full",
        })
    }
}

/// What a scheduler keeps in each task.
pub trait Schedule: Send + Sync + Sized + 'static {
    /// Queue a task that became runnable. This runs inside wakers.
    fn schedule(task: Runnable<Self>);
    /// The future is destroyed. Called once, before the handle is notified.
    fn finished(&self) {}
}

enum Stage<F: Future> {
    Future(F),
    Output(Result<F::Output, JoinError>),
    Empty,
}

struct Task<F: Future, H> {
    header: H,
    // Last, because the future can be large.
    cells: Cells<Stage<F>, Option<Waker>>,
}

/// An invariant that protects memory does not hold. Unwinding would continue with
/// memory in an unknown state.
#[cold]
fn broken() -> ! {
    eprintln!("ritsu: the execution right of a task was duplicated");
    std::process::abort()
}

/// Drop a value of a user. Its panic has nowhere to go.
fn discard<T>(value: T) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        // The payload can panic as well when it is dropped.
        mem::forget(panic);
    }
}

/// Wakers are code of a user and can panic.
pub(crate) fn call(waker: Waker) {
    discard(catch_unwind(AssertUnwindSafe(|| waker.wake())));
}

/// Futures above this size get an allocation of their own. A waker that somebody
/// forgot keeps the memory of a task, but not that of such a future.
pub const LARGE: usize = 2048;

/// A new task with its first execution right and its handle.
pub fn new<F, H>(future: F, header: H) -> (Runnable<H>, Handle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    if mem::size_of::<F>() > LARGE {
        allocate::<Pin<Box<F>>, H>(Box::pin(future), header)
    } else {
        allocate::<F, H>(future, header)
    }
}

fn allocate<F, H>(future: F, header: H) -> (Runnable<H>, Handle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    let (cells, token) = Cells::new(Stage::Future(future), None);
    let task = Arc::new(Task::<F, H> { header, cells });
    // The cells stay here until the last reference is gone.
    let side = task.cells.side(token);
    let handle = Handle {
        task: Some(task.clone()),
        side: Some(side),
    };
    (Runnable(Some(task)), handle)
}

/// Bytes that a task with this future occupies, without the two counters of its `Arc`.
pub const fn size_of<F: Future, H>(_: &F) -> usize {
    mem::size_of::<Task<F, H>>()
}

impl<F, H> Task<F, H>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    /// Destroy the future, publish the result and deliver it.
    fn finish(
        &self,
        mut running: Running<'_, Stage<F>, Option<Waker>>,
        mut result: Result<F::Output, JoinError>,
    ) {
        // Assigning drops the future in place.
        let destroyed = catch_unwind(AssertUnwindSafe(|| {
            running.with(|stage| *stage = Stage::Empty)
        }));
        if let Err(panic) = destroyed {
            discard(mem::replace(&mut result, Err(JoinError::Panicked(panic))));
        }
        running.with(|stage| *stage = Stage::Output(result));
        self.header.finished();
        let Finished { waker, stage } = running.finish();
        if let Some(waker) = waker.and_then(|mut waker| waker.with(Option::take)) {
            call(waker);
        }
        if let Some(stage) = stage {
            discard(take(stage));
        }
    }
}

/// Only an output can be here, and that may move.
fn take<F: Future>(mut stage: Owned<'_, Stage<F>>) -> Stage<F> {
    stage.with(|stage| mem::replace(stage, Stage::Empty))
}

impl<F, H> Wake for Task<F, H>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    fn wake(self: Arc<Self>) {
        if self.cells.wake() {
            H::schedule(Runnable(Some(self)));
        }
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if self.cells.wake() {
            H::schedule(Runnable(Some(self.clone())));
        }
    }
}

trait Run<H: Schedule>: Send + Sync {
    fn header(&self) -> &H;
    fn abort(self: Arc<Self>);
    /// Only for the holder of the right.
    fn run(self: Arc<Self>) -> Option<Runnable<H>>;
    /// Only for the holder of the right.
    fn cancel(&self);
}

impl<F, H> Run<H> for Task<F, H>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    fn header(&self) -> &H {
        &self.header
    }

    fn abort(self: Arc<Self>) {
        if self.cells.abort() {
            H::schedule(Runnable(Some(self)));
        }
    }

    #[allow(unsafe_code)]
    fn run(self: Arc<Self>) -> Option<Runnable<H>> {
        let (mut running, cancel) = self.cells.begin();
        if cancel {
            self.finish(running, Err(JoinError::Cancelled));
            return None;
        }
        let waker = Waker::from(self.clone());
        let mut context = Context::from_waker(&waker);
        let polled = catch_unwind(AssertUnwindSafe(|| {
            running.with(|stage| match stage {
                // SAFETY: the future lies in an Arc and is dropped where it is, in `finish` or
                // with the task.
                Stage::Future(future) => unsafe { Pin::new_unchecked(future) }.poll(&mut context),
                _ => broken(),
            })
        }));
        match polled {
            Ok(Poll::Pending) => {
                let kept = running.pause();
                return kept.then(|| Runnable(Some(self)));
            }
            Ok(Poll::Ready(output)) => self.finish(running, Ok(output)),
            Err(panic) => self.finish(running, Err(JoinError::Panicked(panic))),
        }
        None
    }

    fn cancel(&self) {
        let (running, _) = self.cells.begin();
        self.finish(running, Err(JoinError::Cancelled));
    }
}

/// The right to poll or destroy the future of one task, and the duty to do it.
///
/// At most one exists for each task. Dropping it cancels the task, so a queue that is
/// dropped leaves no future behind.
pub struct Runnable<H: Schedule>(Option<Arc<dyn Run<H>>>);

impl<H: Schedule> Runnable<H> {
    /// Poll the task once, or destroy it if that was requested. Returns the task if it
    /// was woken during the poll. Queue it again behind the others.
    pub fn run(mut self) -> Option<Self> {
        self.0.take().and_then(Run::run)
    }

    /// What the scheduler stored in the task.
    pub fn header(&self) -> &H {
        self.0.as_ref().unwrap_or_else(|| broken()).header()
    }

    /// A reference that can cancel the task, for a list of all tasks.
    pub fn reference(&self) -> Reference<H> {
        Reference(self.0.clone().unwrap_or_else(|| broken()))
    }
}

impl<H: Schedule> Drop for Runnable<H> {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.cancel();
        }
    }
}

/// Keeps the memory of a task and can cancel it. It has no other right.
pub struct Reference<H: Schedule>(Arc<dyn Run<H>>);

impl<H: Schedule> Clone for Reference<H> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<H: Schedule> Reference<H> {
    /// Ask the holder of the right to destroy the future.
    pub fn abort(self) {
        self.0.abort();
    }

    /// Whether both refer to the same task.
    pub fn is(&self, task: &Runnable<H>) -> bool {
        task.0
            .as_ref()
            .is_some_and(|task| Arc::ptr_eq(&self.0, task))
    }
}

trait Join<T>: Send + Sync {
    /// The side is there before and after each call, until the output goes out.
    fn join(
        &self,
        waker: &Waker,
        side: &mut Option<Side<Option<Waker>>>,
    ) -> Poll<Result<T, JoinError>>;
    fn detach(&self, side: Side<Option<Waker>>);
    fn abort(self: Arc<Self>);
    fn is_finished(&self) -> bool;
}

fn output<F: Future>(stage: Owned<'_, Stage<F>>) -> Result<F::Output, JoinError> {
    match take(stage) {
        Stage::Output(output) => output,
        _ => broken(),
    }
}

impl<F, H> Join<F::Output> for Task<F, H>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    fn join(
        &self,
        waker: &Waker,
        side: &mut Option<Side<Option<Waker>>>,
    ) -> Poll<Result<F::Output, JoinError>> {
        let old = side.take().unwrap_or_else(|| broken());
        let mut own = match self.cells.reclaim(old) {
            Ok(own) => own,
            Err(stage) => return Poll::Ready(output(stage)),
        };
        let mut old = None;
        // `will_wake` is no code of a user.
        let same = |old: &mut Option<Waker>| old.as_ref().is_some_and(|old| old.will_wake(waker));
        if !own.with(same) {
            // `clone` is, so it runs outside the access, and its panic keeps the handle whole.
            match catch_unwind(AssertUnwindSafe(|| waker.clone())) {
                Ok(new) => old = own.with(|slot| slot.replace(new)),
                Err(panic) => {
                    *side = Some(own.keep());
                    resume_unwind(panic);
                }
            }
        }
        let armed = own.arm();
        discard(old);
        match armed {
            Ok(armed) => {
                *side = Some(armed);
                Poll::Pending
            }
            Err(stage) => Poll::Ready(output(stage)),
        }
    }

    fn detach(&self, side: Side<Option<Waker>>) {
        let Finished { waker, stage } = self.cells.detach(side);
        if let Some(stage) = stage {
            discard(take(stage));
        }
        if let Some(mut waker) = waker {
            discard(waker.with(Option::take));
        }
    }

    fn abort(self: Arc<Self>) {
        Run::abort(self);
    }

    fn is_finished(&self) -> bool {
        self.cells.is_done()
    }
}

/// Waits for the output of a task. Dropping it cancels the task.
#[must_use = "dropping a task cancels it, use detach to let it run"]
pub struct Handle<T> {
    task: Option<Arc<dyn Join<T>>>,
    /// None after the output went out, and for a task that never started.
    side: Option<Side<Option<Waker>>>,
}

impl<T> Handle<T> {
    /// Let the task run without a handle. Its output is dropped.
    pub fn detach(mut self) {
        if let (Some(task), Some(side)) = (self.task.take(), self.side.take()) {
            task.detach(side);
        }
    }

    /// Ask for the end of the task without waiting. The handle then returns
    /// [`JoinError::Cancelled`], or the output if the task was faster.
    pub fn cancel(&self) {
        if let Some(task) = &self.task {
            task.clone().abort();
        }
    }

    /// A handle of a task that never started.
    pub(crate) fn refused(error: JoinError) -> Self
    where
        T: Send + 'static,
    {
        struct Refused(std::sync::Mutex<Option<JoinError>>);
        impl<T> Join<T> for Refused {
            fn join(
                &self,
                _: &Waker,
                _: &mut Option<Side<Option<Waker>>>,
            ) -> Poll<Result<T, JoinError>> {
                let error = self.0.lock().unwrap().take();
                Poll::Ready(Err(error.unwrap_or(JoinError::Cancelled)))
            }
            fn detach(&self, _: Side<Option<Waker>>) {}
            fn abort(self: Arc<Self>) {}
            fn is_finished(&self) -> bool {
                true
            }
        }
        Self {
            task: Some(Arc::new(Refused(std::sync::Mutex::new(Some(error))))),
            side: None,
        }
    }

    /// Whether the output is ready or was taken.
    pub fn is_finished(&self) -> bool {
        self.task.as_ref().is_none_or(|task| task.is_finished())
    }
}

impl<T> Future for Handle<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let task = this
            .task
            .as_ref()
            .expect("a handle was polled after its end");
        let result = task.join(context.waker(), &mut this.side);
        if result.is_ready() {
            this.task = None;
        }
        result
    }
}

impl<T> Drop for Handle<T> {
    fn drop(&mut self) {
        if let (Some(task), Some(side)) = (self.task.take(), self.side.take()) {
            task.detach(side);
            task.abort();
        }
    }
}
