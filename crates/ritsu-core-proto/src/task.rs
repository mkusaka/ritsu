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
#[path = "task/cell.rs"]
mod cell;
#[path = "task/rights.rs"]
mod rights;
#[path = "task/word.rs"]
mod word;
use crate::base::{panicked, Panic};
#[cfg(feature = "runtime-debug")]
use crate::debug;
use cell::Owned;
pub use rights::Retired;
use rights::{Cells, Finished, Running, Side, Waited};
use std::{
    any::Any,
    collections::VecDeque,
    fmt,
    future::Future,
    mem,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    pin::Pin,
    // A waker needs this Arc in every build.
    sync::{Arc, Weak},
    task::{Context, Poll, Wake, Waker},
};

/// Why a task has no output.
pub enum JoinError {
    /// It was cancelled before it finished.
    Cancelled,
    /// Its poll or its destructor panicked. This has the payload.
    Panicked(Panic),
    /// Its scope was full or closed, so it never started.
    Full,
    /// The time of its scope is over. It was stopped, or it never started.
    Late,
    /// Its runtime was shutting down, so it never started.
    Closed,
}

impl JoinError {
    /// The task was aborted, or its runtime or the time of its scope ended.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Late | Self::Closed)
    }

    /// The time of its scope is over.
    pub fn is_late(&self) -> bool {
        matches!(self, Self::Late)
    }

    /// It was spawned after a shutdown of its runtime had begun. No later spawn there succeeds.
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// The task panicked.
    pub fn is_panic(&self) -> bool {
        matches!(self, Self::Panicked(_))
    }

    /// Take the payload of the panic, for [`resume_unwind`].
    ///
    /// # Panics
    /// Panics if the task did not. See [`Self::try_into_panic`].
    pub fn into_panic(self) -> Box<dyn Any + Send> {
        self.try_into_panic()
            .expect("the task has no panic payload")
    }

    /// Take the payload of the panic, or return the error if there is none.
    pub fn try_into_panic(self) -> Result<Box<dyn Any + Send>, Self> {
        match self {
            Self::Panicked(panic) => Ok(panic.into_panic()),
            other => Err(other),
        }
    }
}

impl fmt::Debug for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Panicked(panic) => panic.fmt(f),
            Self::Full => f.write_str("Full"),
            Self::Late => f.write_str("Late"),
            Self::Closed => f.write_str("Closed"),
        }
    }
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("task was cancelled"),
            Self::Panicked(panic) => fmt::Display::fmt(panic, f),
            Self::Full => f.write_str("the scope of the task was full"),
            Self::Late => f.write_str("the time of the scope of the task is over"),
            Self::Closed => f.write_str("the runtime of the task is shutting down"),
        }
    }
}

impl std::error::Error for JoinError {}

/// A payload cannot be compared, so a panic is not equal to anything.
impl PartialEq for JoinError {
    fn eq(&self, other: &Self) -> bool {
        !self.is_panic() && mem::discriminant(self) == mem::discriminant(other)
    }
}

impl From<JoinError> for std::io::Error {
    /// Keeps the error as the source of an error of kind Other.
    fn from(error: JoinError) -> Self {
        Self::other(error)
    }
}

/// What a scheduler keeps in each task.
pub trait Schedule: Send + Sync + Sized + 'static {
    /// Queue a task that became runnable. This runs inside wakers.
    fn schedule(task: Runnable<Self>);
    /// The future is destroyed, which the argument proves. Called once, before the handle is notified.
    ///
    /// The result is called when the output is there and its joiner was told.
    fn finished(&self, _: Retired) -> Later {
        Later::default()
    }
    /// What the handle gets if the task is aborted. Called once, when its future is about to be
    /// destroyed. **This must neither panic nor wait**, or the task would never end for its handle.
    fn aborted(&self) -> JoinError {
        JoinError::Cancelled
    }
}

/// How a task keeps an output of type `T` until its handle takes it: as it is, or in a box.
trait Keep<T>: Send + 'static {
    fn keep(output: T) -> Self;
    fn give(self) -> T;
}

impl<T: Send + 'static> Keep<T> for T {
    #[inline(always)]
    fn keep(output: T) -> Self {
        output
    }
    #[inline(always)]
    fn give(self) -> T {
        self
    }
}

impl<T: Send + 'static> Keep<T> for Box<T> {
    fn keep(output: T) -> Self {
        Self::new(output)
    }
    fn give(self) -> T {
        *self
    }
}

enum Stage<F, K> {
    Future(F),
    Output(Result<K, JoinError>),
    Empty,
}

impl<F: Future, K> Running<'_, Stage<F, K>, Option<Waker>> {
    #[inline]
    #[allow(unsafe_code)]
    fn poll_future(&mut self, context: &mut Context<'_>) -> Poll<F::Output> {
        self.with(|stage| match stage {
            // SAFETY: the execution right is unique. The task's Arc keeps the stage
            // in place, and clear_future destroys a live future without moving it.
            Stage::Future(future) => unsafe { Pin::new_unchecked(future) }.poll(context),
            _ => broken(),
        })
    }

    #[inline]
    fn clear_future(&mut self) {
        // Assignment drops the future in its original slot.
        self.with(|stage| *stage = Stage::Empty);
    }
}

#[cfg(kani)]
#[path = "task/kani_pin.rs"]
mod kani_pin;

/// `K` keeps the output of `F`.
struct Task<F, K, H> {
    header: H,
    #[cfg(feature = "runtime-debug")]
    debug: debug::Task,
    // Last, because the future can be large.
    cells: Cells<Stage<F, K>, Option<Waker>>,
}

/// An invariant that protects memory does not hold. Unwinding would continue with
/// memory in an unknown state.
#[cold]
fn broken() -> ! {
    eprintln!("ritsu: the execution right of a task was duplicated");
    std::process::abort()
}

/// Drop a value of a user. Its panic has nowhere to go.
#[doc(hidden)]
pub fn discard<T>(value: T) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        // The payload can panic as well when it is dropped. That ends here.
        if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(panic))) {
            mem::forget(second);
        }
    }
}

// Verus cannot capture a mutable tracked log in a closure. Keep only the
// standard panic boundary outside the checked callback body.
macro_rules! contain {
    ($(#[$attr:meta])* pub(crate) fn call($w:ident: Waker) $body:block) => {
        pub(crate) fn call($w: Waker) {
            super::discard(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || $body,
            )));
        }
    };
}
#[path = "task/requests.rs"]
mod requests;
pub(crate) use requests::{call, deliver};

/// Wakers of others that still have to be called. They are code of users and can block for any time.
/// So call them last: without a lock, and after everything that somebody else waits for.
///
/// Every end of a task has one, and nearly all are empty. So that costs one pointer that is null.
#[must_use = "somebody waits for these calls"]
#[derive(Default)]
#[allow(
    clippy::box_collection,
    reason = "the queue itself would cost each end of a task about 40 instructions"
)]
pub struct Later(Option<Box<VecDeque<Waker>>>);

impl Later {
    /// Call them, one after another. If one blocks, those behind it wait.
    #[inline]
    pub fn run(self) {
        if let Some(wakers) = self.0 {
            requests::deferred(*wakers);
        }
    }

    /// These come after the others.
    #[inline]
    pub(crate) fn and(self, more: Self) -> Self {
        match (self.0, more.0) {
            (Some(mut first), Some(second)) => {
                first.extend(*second);
                Self(Some(first))
            }
            (first, second) => Self(first.or(second)),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// Take at most this many from the front.
    pub(crate) fn portion(&mut self, most: usize) -> Self {
        let Some(wakers) = &mut self.0 else {
            return Self::default();
        };
        let count = wakers.len().min(most);
        let portion = wakers.drain(..count).collect();
        if wakers.is_empty() {
            self.0 = None;
        }
        portion
    }
}

impl FromIterator<Waker> for Later {
    fn from_iter<I: IntoIterator<Item = Waker>>(wakers: I) -> Self {
        let wakers: VecDeque<_> = wakers.into_iter().collect();
        Self((!wakers.is_empty()).then(|| Box::new(wakers)))
    }
}

/// Futures and outputs above this size get an allocation of their own. A waker that somebody
/// forgot keeps the memory of a task, but not that of such a future or output.
pub const LARGE: usize = 2048;

/// A new task with its first execution right and its handle.
#[cfg_attr(feature = "runtime-debug", track_caller)]
pub fn new<F, H>(future: F, header: H) -> (Runnable<H>, Handle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    H: Schedule,
{
    // Both sizes are constants, so one of the four is compiled for each future.
    let large_output = mem::size_of::<F::Output>() > LARGE;
    match (mem::size_of::<F>() > LARGE, large_output) {
        (false, false) => allocate::<F, F::Output, H>(future, header),
        (true, false) => allocate::<_, F::Output, H>(Box::pin(future), header),
        (false, true) => allocate::<F, Box<F::Output>, H>(future, header),
        (true, true) => allocate::<_, Box<F::Output>, H>(Box::pin(future), header),
    }
}

#[cfg_attr(feature = "runtime-debug", track_caller)]
fn allocate<F, K, H>(future: F, header: H) -> (Runnable<H>, Handle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    let (cells, token) = Cells::new(Stage::Future(future), None);
    let task = Arc::new(Task::<F, K, H> {
        header,
        #[cfg(feature = "runtime-debug")]
        debug: debug::Task::spawn(),
        cells,
    });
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
    mem::size_of::<Task<F, F::Output, H>>()
}

impl<F, K, H> Task<F, K, H>
where
    F: Future + Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    #[inline(always)]
    fn notify(&self) -> bool {
        #[cfg(feature = "runtime-debug")]
        return self.debug.wake(|| self.cells.wake());
        #[cfg(not(feature = "runtime-debug"))]
        self.cells.wake()
    }

    /// Destroy the future, publish the result and deliver it.
    fn finish(
        &self,
        mut running: Running<'_, Stage<F, K>, Option<Waker>>,
        mut result: Result<K, JoinError>,
    ) {
        #[cfg(feature = "runtime-debug")]
        self.debug.retire();
        let destroyed = catch_unwind(AssertUnwindSafe(|| running.clear_future()));
        if let Err(panic) = destroyed {
            if matches!(result, Err(JoinError::Panicked(_))) {
                // The first panic is the cause.
                discard(panic);
            } else {
                let error = JoinError::Panicked(panicked(panic));
                discard(mem::replace(&mut result, Err(error)));
            }
        }
        let mut later = Later::default();
        let store = |retired| later = self.header.finished(retired);
        let (waker, stage) = running.end(Stage::Output(result), store);
        // Each of these can block. Whoever waits for this task comes first, then those who wait for
        // its place, and then the output that nobody waits for.
        if let Some(waker) = waker {
            #[cfg(feature = "runtime-debug")]
            let _source = debug::from(debug::Event::Join, self.debug.id());
            call(waker);
        }
        later.run();
        if let Some(stage) = stage {
            discard(take(stage));
        }
    }
}

/// Only an output can be here, and that may move.
fn take<F, K>(mut stage: Owned<'_, Stage<F, K>>) -> Stage<F, K> {
    stage.with(|stage| mem::replace(stage, Stage::Empty))
}

impl<F, K, H> Wake for Task<F, K, H>
where
    F: Future + Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    fn wake(self: Arc<Self>) {
        if self.notify() {
            H::schedule(Runnable(Some(self)));
        }
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if self.notify() {
            H::schedule(Runnable(Some(self.clone())));
        }
    }
}

trait Run<H: Schedule>: Send + Sync {
    fn header(&self) -> &H;
    fn retired(&self) -> bool;
    /// The type of the future. It costs no memory in the task.
    fn kind(&self) -> &'static str;
    fn abort(self: Arc<Self>);
    /// Only for the holder of the right.
    fn run(self: Arc<Self>) -> Option<Runnable<H>>;
    /// Only for the holder of the right.
    fn cancel(&self);
}

impl<F, K, H> Run<H> for Task<F, K, H>
where
    F: Future + Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    fn header(&self) -> &H {
        &self.header
    }

    fn retired(&self) -> bool {
        self.cells.is_done()
    }

    fn kind(&self) -> &'static str {
        std::any::type_name::<F>()
    }

    fn abort(self: Arc<Self>) {
        if self.cells.abort() {
            H::schedule(Runnable(Some(self)));
        }
    }

    fn run(self: Arc<Self>) -> Option<Runnable<H>> {
        let (mut running, cancel) = self.cells.begin();
        if cancel {
            self.finish(running, Err(self.header.aborted()));
            return None;
        }
        // Only successful Begin, never a cancellation turn. The header type is
        // static, so the compiler can discard this for other schedulers.
        #[cfg(feature = "counters")]
        let _measurement = crate::metrics::poll(&self.header);
        let waker = Waker::from(self.clone());
        let mut context = Context::from_waker(&waker);
        #[cfg(feature = "replacement-candidate")]
        let poll = crate::runtime::begin_poll::<H>(&waker);
        #[cfg(feature = "runtime-debug")]
        let turn = {
            crate::debug::locks::poll();
            self.debug.poll()
        };
        let polled = catch_unwind(AssertUnwindSafe(|| running.poll_future(&mut context)));
        #[cfg(feature = "replacement-candidate")]
        drop(poll);
        #[cfg(feature = "metric-times")]
        crate::metrics::end_turn(_measurement);
        match polled {
            Ok(Poll::Pending) => {
                #[cfg(feature = "runtime-debug")]
                let kept = turn.pending(|| running.pause());
                #[cfg(not(feature = "runtime-debug"))]
                let kept = running.pause();
                return kept.then(|| Runnable(Some(self)));
            }
            Ok(Poll::Ready(output)) => {
                #[cfg(feature = "runtime-debug")]
                turn.ready();
                self.finish(running, Ok(K::keep(output)));
            }
            Err(panic) => {
                #[cfg(feature = "runtime-debug")]
                turn.panicked();
                self.finish(running, Err(JoinError::Panicked(panicked(panic))));
            }
        }
        None
    }

    fn cancel(&self) {
        let (running, _) = self.cells.begin();
        self.finish(running, Err(self.header.aborted()));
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

    #[cfg(feature = "replacement-candidate")]
    pub(crate) fn wake_data(&self) -> *const () {
        Arc::as_ptr(self.0.as_ref().unwrap_or_else(|| broken())).cast()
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
///
/// After normal retirement the cells are empty by the last Arc release. A custom scheduler
/// that does not keep a task registered can instead drop a pending future on that release.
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

    /// The type of its future, such as `my_app::serve::{{closure}}`.
    pub fn kind(&self) -> &'static str {
        self.0.kind()
    }

    pub(crate) fn retired(&self) -> bool {
        self.0.retired()
    }

    // The task waker is made from a clone of this same Arc in Run::run.
    #[cfg(feature = "counters")]
    pub(crate) fn identity(&self) -> (&H, *const ()) {
        (self.0.header(), Arc::as_ptr(&self.0).cast())
    }

    /// Whether both refer to the same task.
    pub fn is(&self, task: &Runnable<H>) -> bool {
        task.0
            .as_ref()
            .is_some_and(|task| Arc::ptr_eq(&self.0, task))
    }
}

trait Abort: Send + Sync {
    /// Ask the holder of the right to destroy the future.
    fn abort(self: Arc<Self>);
}

trait Join<T>: Abort {
    #[cfg(feature = "runtime-debug")]
    fn debug_id(&self) -> u64;

    /// The side is there before and after each call, until the output goes out.
    fn join(
        &self,
        waker: &Waker,
        side: &mut Option<Side<Option<Waker>>>,
    ) -> Poll<Result<T, JoinError>>;
    fn detach(&self, side: Side<Option<Waker>>);
    /// Drop the waker of the last call. Returns the output if the task ended first.
    fn unregister(&self, side: &mut Option<Side<Option<Waker>>>) -> Option<Result<T, JoinError>>;
    fn is_finished(&self) -> bool;
}

fn output<F, K: Keep<T>, T>(stage: Owned<'_, Stage<F, K>>) -> Result<T, JoinError> {
    match take(stage) {
        Stage::Output(output) => output.map(K::give),
        _ => broken(),
    }
}

impl<F, K, H> Abort for Task<F, K, H>
where
    F: Future + Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    fn abort(self: Arc<Self>) {
        Run::abort(self);
    }
}

impl<F, K, H> Join<F::Output> for Task<F, K, H>
where
    F: Future + Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    #[cfg(feature = "runtime-debug")]
    fn debug_id(&self) -> u64 {
        self.debug.id()
    }

    fn join(
        &self,
        waker: &Waker,
        side: &mut Option<Side<Option<Waker>>>,
    ) -> Poll<Result<F::Output, JoinError>> {
        // `will_wake` is no code of a user. `clone` is, so it runs outside the access, and its
        // panic keeps the handle whole.
        let same = |old: &Waker| old.will_wake(waker);
        let clone = || catch_unwind(AssertUnwindSafe(|| waker.clone()));
        match self.cells.wait(side, same, clone) {
            Waited::Pending(old) => {
                discard(old);
                Poll::Pending
            }
            Waited::Ready(stage, old, left) => {
                discard(old);
                discard(left);
                Poll::Ready(output(stage))
            }
            Waited::Failed(panic) => resume_unwind(panic),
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

    fn unregister(
        &self,
        side: &mut Option<Side<Option<Waker>>>,
    ) -> Option<Result<F::Output, JoinError>> {
        // The end has called the waker and dropped it.
        if self.cells.is_done() {
            return None;
        }
        side.as_ref()?;
        match self.cells.forget(side) {
            Ok(waker) => {
                discard(waker);
                None
            }
            Err((stage, left)) => {
                discard(left);
                Some(output(stage))
            }
        }
    }

    fn is_finished(&self) -> bool {
        self.cells.is_done()
    }
}

/// A task whose result is there without a task that runs.
struct Ended<T>(std::sync::Mutex<Option<Result<T, JoinError>>>);

impl<T> Drop for Ended<T> {
    fn drop(&mut self) {
        // As for every output that nobody takes.
        discard(self.0.get_mut().map(Option::take));
    }
}

impl<T: Send> Abort for Ended<T> {
    fn abort(self: Arc<Self>) {}
}

impl<T: Send> Join<T> for Ended<T> {
    #[cfg(feature = "runtime-debug")]
    fn debug_id(&self) -> u64 {
        0
    }

    fn join(&self, _: &Waker, _: &mut Option<Side<Option<Waker>>>) -> Poll<Result<T, JoinError>> {
        #[cfg(feature = "runtime-debug")]
        let result = runtime_lock!(&self.0, TaskCell).take();
        #[cfg(not(feature = "runtime-debug"))]
        let result = self.0.lock().unwrap().take();
        Poll::Ready(result.unwrap_or(Err(JoinError::Cancelled)))
    }
    fn detach(&self, _: Side<Option<Waker>>) {}
    fn unregister(&self, _: &mut Option<Side<Option<Waker>>>) -> Option<Result<T, JoinError>> {
        None
    }
    fn is_finished(&self) -> bool {
        true
    }
}

#[test]
fn an_ended_task_discloses_its_stored_result_once() {
    for (result, expected) in [
        (Ok(Box::new(7)), Ok(Box::new(7))),
        (Err(JoinError::Closed), Err(JoinError::Closed)),
    ] {
        let task = Ended(std::sync::Mutex::new(Some(result)));
        let mut side = None;
        assert_eq!(task.join(Waker::noop(), &mut side), Poll::Ready(expected));
        assert_eq!(
            task.join(Waker::noop(), &mut side),
            Poll::Ready(Err(JoinError::Cancelled))
        );
        assert!(side.is_none());
    }
}

#[test]
fn shutdown_and_panic_results_keep_distinct_meanings() {
    use JoinError::*;
    let cases = [
        (Cancelled, [true, false, false]),
        (Full, [false, false, false]),
        (Late, [true, true, false]),
        (Closed, [true, false, true]),
        (
            Panicked(panicked(Box::new("fixture"))),
            [false, false, false],
        ),
    ];
    for (i, (error, expected)) in cases.iter().enumerate() {
        assert_eq!(
            [error.is_cancelled(), error.is_late(), error.is_closed()],
            *expected
        );
        for (j, (other, _)) in cases.iter().enumerate() {
            assert_eq!(error == other, i == j && !error.is_panic());
        }
    }
}

#[test]
fn an_unclaimed_ended_output_drops_once_and_contains_its_panic() {
    struct Output(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for Output {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            panic!("output destructor");
        }
    }
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    drop(Ended(std::sync::Mutex::new(Some(Ok(Output(
        drops.clone(),
    ))))));
    assert_eq!(drops.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[cfg(feature = "replacement-candidate")]
#[test]
fn runnable_and_waker_name_the_same_allocation_only() {
    struct Here;
    impl Schedule for Here {
        fn schedule(_: Runnable<Self>) {
            unreachable!();
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (runnable, _handle) = new(
        std::future::poll_fn(move |cx| {
            tx.send(cx.waker().clone()).unwrap();
            Poll::Ready(())
        }),
        Here,
    );
    let (other, _other_handle) = new(async {}, Here);
    let reference = runnable.reference();
    assert!(reference.is(&runnable));
    assert!(!reference.is(&other));
    let data = runnable.wake_data();
    assert!(runnable.run().is_none());
    assert_eq!(rx.try_recv().unwrap().data(), data);
}

/// The right to abort a task, apart from its handle. It neither keeps the task running nor
/// aborts it when it is dropped. After the end of the task it does nothing, and it never
/// reaches a later one.
///
/// **It keeps memory.** While one exists, the allocation of the task stays, although its
/// future and output are gone. That is at most about 2.1 KB, because a future or an output above
/// [`LARGE`] has an allocation of its own.
#[derive(Clone)]
pub struct AbortHandle(Weak<dyn Abort>);

impl AbortHandle {
    /// For a task whose output was taken.
    pub(crate) fn of_nothing() -> Self {
        Self(Weak::<Ended<()>>::new())
    }

    /// Ask for the end of the task without waiting. A poll in progress can still finish it.
    pub fn abort(&self) {
        if let Some(task) = self.0.upgrade() {
            task.abort();
        }
    }
}

impl fmt::Debug for AbortHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AbortHandle")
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
    /// Await the result with the caller's location in the debug history.
    #[cfg(feature = "runtime-debug")]
    #[track_caller]
    pub fn join_at(self) -> debug::Region<Self> {
        debug::at(self)
    }

    /// Let the task run without a handle. Its output is dropped.
    pub fn detach(mut self) {
        if let (Some(task), Some(side)) = (self.task.take(), self.side.take()) {
            task.detach(side);
        }
    }

    /// Ask for the end of the task without waiting. The handle then returns
    /// [`JoinError::Cancelled`], or the output if the task was faster.
    pub fn abort(&self) {
        if let Some(task) = &self.task {
            task.clone().abort();
        }
    }

    /// The right to abort the task, for somebody who does not wait for it.
    pub fn abort_handle(&self) -> AbortHandle {
        match &self.task {
            Some(task) => AbortHandle(Arc::downgrade(&(task.clone() as Arc<dyn Abort>))),
            None => AbortHandle::of_nothing(),
        }
    }

    /// Forget the waker of the last poll. The output stays.
    pub fn unregister(&mut self)
    where
        T: Send + 'static,
    {
        let Some(task) = &self.task else { return };
        if let Some(result) = task.unregister(&mut self.side) {
            // The end came right now. Keep the output for the next poll.
            self.task = Some(Arc::new(Ended(std::sync::Mutex::new(Some(result)))));
        }
    }

    /// A handle of a task that never started.
    pub(crate) fn refused(error: JoinError) -> Self
    where
        T: Send + 'static,
    {
        Self {
            task: Some(Arc::new(Ended(std::sync::Mutex::new(Some(Err(error)))))),
            side: None,
        }
    }

    /// Whether the output is ready or was taken.
    pub fn is_finished(&self) -> bool {
        self.task.as_ref().is_none_or(|task| task.is_finished())
    }
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle")
            .field("consumed", &self.task.is_none())
            .finish_non_exhaustive()
    }
}

impl<T> Future for Handle<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let Some(task) = &this.task else {
            // The output was taken before.
            return Poll::Ready(Err(JoinError::Cancelled));
        };
        let result = task.join(context.waker(), &mut this.side);
        #[cfg(feature = "runtime-debug")]
        if result.is_pending() {
            debug::waiting(debug::Wait::Join {
                task: task.debug_id(),
            });
        }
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
