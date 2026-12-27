//! One allocation for a task: its word, its future or output, and the waker of its
//! handle. This is the only module with unsafe code.
//!
//! # Contract
//!
//! The task lies in an `Arc`. Nothing in it moves before the last reference is gone.
//! The two [`Cell`]s are the only memory that is not atomic or constant. At every
//! moment each has at most one owner, and only the owner touches it:
//!
//! | Cell | Owner |
//! | --- | --- |
//! | `stage`, before DONE | The [`Runnable`]. Nobody while none exists |
//! | `stage`, after DONE | The handle if HANDLE was set at that moment, else the one who set DONE |
//! | `waker`, JOINING clear | The handle |
//! | `waker`, JOINING set before DONE | Nobody, and at DONE the one who sets it |
//!
//! Ownership changes only with the operations of [`state`](crate::state) on one word.
//! `proofs/task_state.rs` proves the table for any number of threads. The proof
//! assumes sequential consistency, so all of them are `SeqCst`. That costs nothing:
//! x86-64 has the same code for every ordering, and arm64 the same as for acquire
//! and release, except for one load. See `docs/task-core-prototype.md`.
//!
//! `OnThread` lets a future that is not `Send` use the same storage. It claims to be
//! `Send`, and each access from another thread than the first ends the process. The
//! scheduler never does that, because it runs and destroys pinned tasks on their worker.
//!
//! Three more facts are not in the proof. Miri and Loom test them:
//!
//! - **Pinning.** The future is created inside the allocation, is only reached through
//!   `Pin`, and is dropped in place before its memory gets another value. Nobody makes a
//!   shared reference to it, not even to read a field beside it: that would end the
//!   borrows that the future keeps into itself. Miri found this mistake in `OnThread`.
//! - **Threads.** `Cell<T>` is `Sync` for `T: Send`, like a mutex, because its owners
//!   can be different threads, but never at once.
//! - **Panics.** Each access ends before a caller can see its panic. A destructor that
//!   panics counts as run. The value is not dropped again.
//!
//! If an operation finds that the right was duplicated, the process ends.
#![allow(unsafe_code)]
#![cfg_attr(feature = "checked-cells", allow(unused_unsafe))]
#![allow(clippy::redundant_pattern_matching)]
use crate::{
    state::{self, Op},
    sys::sync::atomic::{AtomicU32, Ordering::SeqCst},
};
use std::{
    any::Any,
    fmt,
    future::Future,
    mem,
    panic::{catch_unwind, AssertUnwindSafe},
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

#[cfg(not(feature = "checked-cells"))]
mod cell {
    use crate::sys::cell::UnsafeCell;

    /// Memory with one owner at a time. See the contract of the parent module.
    pub(super) struct Cell<T>(UnsafeCell<T>);

    // SAFETY: only the owner reaches the value, and it can be on any thread. So the
    // value moves between threads but is never shared.
    unsafe impl<T: Send> Sync for Cell<T> {}

    impl<T> Cell<T> {
        pub(super) fn new(value: T) -> Self {
            Self(UnsafeCell::new(value))
        }

        /// # Safety
        ///
        /// The caller owns this cell until the call returns, and `access` does not
        /// call this again.
        #[inline(always)]
        pub(super) unsafe fn with<R>(&self, access: impl FnOnce(&mut T) -> R) -> R {
            // SAFETY: the pointer is valid, and the caller promises that it is the
            // only one in use.
            self.0.with_mut(|value| access(unsafe { &mut *value }))
        }
    }
}

#[cfg(feature = "checked-cells")]
mod cell {
    use crate::sys::sync::Mutex;

    /// Memory with one owner at a time, which is checked at each access.
    pub(super) struct Cell<T>(Mutex<T>);

    impl<T> Cell<T> {
        pub(super) fn new(value: T) -> Self {
            Self(Mutex::new(value))
        }

        #[inline(always)]
        pub(super) fn with<R>(&self, access: impl FnOnce(&mut T) -> R) -> R {
            use std::sync::TryLockError;
            match self.0.try_lock() {
                Ok(mut value) => access(&mut value),
                // A panic in an earlier access. The value is whole, see the contract.
                Err(TryLockError::Poisoned(value)) => access(&mut value.into_inner()),
                Err(TryLockError::WouldBlock) => super::broken(),
            }
        }
    }
}
use cell::Cell;

#[cfg(not(feature = "boxed-futures"))]
type Held<F> = F;
#[cfg(feature = "boxed-futures")]
type Held<F> = Pin<Box<F>>;

enum Stage<F: Future> {
    Future(Held<F>),
    Output(Result<F::Output, JoinError>),
    Empty,
}

struct Task<F: Future, H> {
    word: AtomicU32,
    header: H,
    waker: Cell<Option<Waker>>,
    // Last, because it can be large.
    stage: Cell<Stage<F>>,
}

/// Storage for futures that are not `Send`. The variants with less unsafe code use a
/// table instead, see `local`.
#[cfg(not(feature = "checked-cells"))]
pub(crate) mod on_thread {
    use super::*;
    // Not those of a model, because a model runs all its threads on one.
    use std::thread::{self, ThreadId};

    /// A value that only the thread that made it can touch, drop or poll.
    pub(crate) struct OnThread<T> {
        // None after `into_inner`.
        value: Option<T>,
        thread: ThreadId,
    }

    // SAFETY: moving the wrapper to another thread moves bytes and nothing else. Every way to
    // the value checks the thread first, and so does the destructor.
    unsafe impl<T> Send for OnThread<T> {}

    impl<T> OnThread<T> {
        pub(crate) fn new(value: T) -> Self {
            Self {
                value: Some(value),
                thread: thread::current().id(),
            }
        }

        pub(crate) fn into_inner(mut self) -> T {
            check(self.thread);
            self.value.take().unwrap_or_else(|| broken())
        }
    }

    fn check(owner: ThreadId) {
        if thread::current().id() != owner {
            broken();
        }
    }

    impl<F: Future> Future for OnThread<F> {
        type Output = OnThread<F::Output>;

        fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
            // SAFETY: nothing is moved out of the wrapper here. The value is pinned with it and
            // only taken out by `into_inner`, which needs a wrapper that is not pinned.
            let this = unsafe { self.get_unchecked_mut() };
            check(this.thread);
            let Some(future) = &mut this.value else {
                broken()
            };
            // SAFETY: as above.
            let future = unsafe { Pin::new_unchecked(future) };
            future.poll(context).map(OnThread::new)
        }
    }

    impl<T> Drop for OnThread<T> {
        fn drop(&mut self) {
            // Not `is_some`, because that would borrow the future.
            if let Some(_) = self.value {
                check(self.thread);
            }
        }
    }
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

#[inline(always)]
fn apply(word: &AtomicU32, op: Op) -> u32 {
    use state::Change;
    match state::word_change(op) {
        Change::Set(bits) => word.fetch_or(bits, SeqCst),
        Change::Clear(bits) => word.fetch_and(!bits, SeqCst),
        Change::Add(bits) => word.fetch_add(bits, SeqCst),
    }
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
    #[cfg(feature = "boxed-futures")]
    return allocate::<F, H>(Box::pin(future), header);
    #[cfg(not(feature = "boxed-futures"))]
    if mem::size_of::<F>() > LARGE {
        allocate::<Pin<Box<F>>, H>(Box::pin(future), header)
    } else {
        allocate::<F, H>(future, header)
    }
}

fn allocate<F, H>(future: Held<F>, header: H) -> (Runnable<H>, Handle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    let task = Arc::new(Task::<F, H> {
        word: AtomicU32::new(state::START),
        header,
        waker: Cell::new(None),
        stage: Cell::new(Stage::Future(future)),
    });
    let handle = Handle {
        task: Some(task.clone()),
        waiting: false,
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
    /// Take the wake. Returns the previous word.
    fn begin(&self) -> u32 {
        let old = apply(&self.word, Op::Begin);
        if !state::can_begin(old) {
            broken();
        }
        old
    }

    /// Destroy the future and publish the result. The caller has the right, has
    /// begun, and gives the right up.
    fn finish(&self, mut result: Result<F::Output, JoinError>) {
        // SAFETY: the caller has the right. Assigning drops the future in place. The
        // destructor cannot reach this cell, because every way to it needs the right.
        let destroyed = catch_unwind(AssertUnwindSafe(|| unsafe {
            self.stage.with(|stage| *stage = Stage::Empty)
        }));
        if let Err(panic) = destroyed {
            discard(mem::replace(&mut result, Err(JoinError::Panicked(panic))));
        }
        // SAFETY: as above. The replaced stage is empty and has no destructor.
        unsafe { self.stage.with(|stage| *stage = Stage::Output(result)) };
        self.header.finished();
        let old = apply(&self.word, Op::Finish);
        if state::must_notify(old) {
            // SAFETY: JOINING was set when we set DONE, so the waker is ours.
            let waker = unsafe { self.waker.with(Option::take) };
            if let Some(waker) = waker {
                call(waker);
            }
        }
        if state::must_discard(old) {
            // SAFETY: HANDLE was clear when we set DONE, so the output is ours.
            discard(unsafe { self.take() });
        }
    }

    /// # Safety
    ///
    /// DONE is set and the caller owns the stage.
    unsafe fn take(&self) -> Stage<F> {
        // SAFETY: promised by the caller. Only an output can be here, and that may
        // move.
        unsafe { self.stage.with(|stage| mem::replace(stage, Stage::Empty)) }
    }
}

impl<F, H> Wake for Task<F, H>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    fn wake(self: Arc<Self>) {
        if state::must_queue(apply(&self.word, Op::Wake)) {
            H::schedule(Runnable(Some(self)));
        }
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if state::must_queue(apply(&self.word, Op::Wake)) {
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
        if state::must_queue(apply(&self.word, Op::Abort)) {
            H::schedule(Runnable(Some(self)));
        }
    }

    fn run(self: Arc<Self>) -> Option<Runnable<H>> {
        if state::must_cancel(self.begin()) {
            self.finish(Err(JoinError::Cancelled));
            return None;
        }
        let waker = Waker::from(self.clone());
        let mut context = Context::from_waker(&waker);
        let polled = catch_unwind(AssertUnwindSafe(|| {
            let poll = |stage: &mut Stage<F>| match stage {
                #[cfg(not(feature = "boxed-futures"))]
                // SAFETY: the future lies in an Arc and is dropped where it is, in
                // `finish` or with the task.
                Stage::Future(future) => unsafe { Pin::new_unchecked(future) }.poll(&mut context),
                #[cfg(feature = "boxed-futures")]
                Stage::Future(future) => future.as_mut().poll(&mut context),
                _ => broken(),
            };
            // SAFETY: we have the right and have begun. A poll cannot get to this
            // cell a second time, because every way to it needs the right.
            unsafe { self.stage.with(poll) }
        }));
        match polled {
            Ok(Poll::Pending) => {
                // From here on somebody else can have the right.
                let kept = state::must_requeue(apply(&self.word, Op::Pause));
                return kept.then(|| Runnable(Some(self)));
            }
            Ok(Poll::Ready(output)) => self.finish(Ok(output)),
            Err(panic) => self.finish(Err(JoinError::Panicked(panic))),
        }
        None
    }

    fn cancel(&self) {
        self.begin();
        self.finish(Err(JoinError::Cancelled));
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
    fn join(&self, waker: &Waker, waiting: &mut bool) -> Poll<Result<T, JoinError>>;
    fn detach(&self, waiting: bool);
    fn abort(self: Arc<Self>);
    fn is_finished(&self) -> bool;
}

impl<F, H> Join<F::Output> for Task<F, H>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    // `waiting` is whether JOINING was set by the previous call. Only the one handle
    // calls this, and not after it has returned the output.
    fn join(&self, waker: &Waker, waiting: &mut bool) -> Poll<Result<F::Output, JoinError>> {
        let output = || {
            // SAFETY: DONE is set and HANDLE is not cleared before `detach`, so the
            // output is ours.
            match unsafe { self.take() } {
                Stage::Output(output) => Poll::Ready(output),
                _ => broken(),
            }
        };
        if self.is_finished() || (*waiting && state::is_done(apply(&self.word, Op::Leave))) {
            // The waker is no longer ours if we were waiting.
            return output();
        }
        // JOINING is clear, so the waker is ours.
        *waiting = false;
        // SAFETY: the waker is ours. `will_wake` is not code of a user.
        let same = |old: &mut Option<Waker>| old.as_ref().is_some_and(|old| old.will_wake(waker));
        if !unsafe { self.waker.with(same) } {
            // Code of a user, so it runs outside the access.
            let new = waker.clone();
            // SAFETY: the waker is still ours.
            let old = unsafe { self.waker.with(|slot| slot.replace(new)) };
            drop(old);
        }
        if state::is_done(apply(&self.word, Op::Join)) {
            return output();
        }
        *waiting = true;
        Poll::Pending
    }

    fn detach(&self, waiting: bool) {
        let done = state::is_done(apply(&self.word, Op::Detach));
        if done {
            // SAFETY: DONE is set and HANDLE was too, so the output is ours.
            discard(unsafe { self.take() });
        }
        if !(done && waiting) {
            // SAFETY: JOINING was clear, or we cleared it before DONE. In both cases
            // the waker is ours.
            discard(unsafe { self.waker.with(Option::take) });
        }
    }

    fn abort(self: Arc<Self>) {
        Run::abort(self);
    }

    fn is_finished(&self) -> bool {
        // DONE never goes away. If it is missing here, a later operation decides.
        state::is_done(self.word.load(SeqCst))
    }
}

/// Waits for the output of a task. Dropping it cancels the task.
#[must_use = "dropping a task cancels it, use detach to let it run"]
pub struct Handle<T> {
    task: Option<Arc<dyn Join<T>>>,
    waiting: bool,
}

impl<T> Handle<T> {
    /// Let the task run without a handle. Its output is dropped.
    pub fn detach(mut self) {
        if let Some(task) = self.task.take() {
            task.detach(self.waiting);
        }
    }

    /// Ask for the end of the task without waiting. The handle then returns
    /// [`JoinError::Cancelled`], or the output if the task was faster.
    pub fn cancel(&self) {
        if let Some(task) = self.task.clone() {
            task.abort();
        }
    }

    /// A handle of a task that never started.
    pub(crate) fn refused(error: JoinError) -> Self
    where
        T: Send + 'static,
    {
        struct Refused(std::sync::Mutex<Option<JoinError>>);
        impl<T> Join<T> for Refused {
            fn join(&self, _: &Waker, _: &mut bool) -> Poll<Result<T, JoinError>> {
                let error = self.0.lock().unwrap().take();
                Poll::Ready(Err(error.unwrap_or(JoinError::Cancelled)))
            }
            fn detach(&self, _: bool) {}
            fn abort(self: Arc<Self>) {}
            fn is_finished(&self) -> bool {
                true
            }
        }
        Self {
            task: Some(Arc::new(Refused(std::sync::Mutex::new(Some(error))))),
            waiting: false,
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
        let result = task.join(context.waker(), &mut this.waiting);
        if result.is_ready() {
            this.task = None;
        }
        result
    }
}

impl<T> Drop for Handle<T> {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.detach(self.waiting);
            task.abort();
        }
    }
}
