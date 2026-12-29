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
use crate::base::{panicked, Panic};
use cell::Owned;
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
    /// The future is destroyed. Called once, before the handle is notified.
    ///
    /// The result is called when the output is there and its joiner was told.
    fn finished(&self) -> Later {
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

/// `K` keeps the output of `F`.
struct Task<F, K, H> {
    header: H,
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
pub(crate) fn discard<T>(value: T) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        // The payload can panic as well when it is dropped. That ends here.
        if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(panic))) {
            mem::forget(second);
        }
    }
}

/// Wakers are code of a user and can panic.
pub(crate) fn call(waker: Waker) {
    discard(catch_unwind(AssertUnwindSafe(|| waker.wake())));
}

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
            Self::call(*wakers);
        }
    }

    #[cold]
    fn call(wakers: VecDeque<Waker>) {
        wakers.into_iter().for_each(call);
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

fn allocate<F, K, H>(future: F, header: H) -> (Runnable<H>, Handle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    K: Keep<F::Output>,
    H: Schedule,
{
    let (cells, token) = Cells::new(Stage::Future(future), None);
    let task = Arc::new(Task::<F, K, H> { header, cells });
    // The cells stay here until the last reference is gone.
    let side = task.cells.side(token);
    let handle = Handle {
        task: Some(task.clone()),
        side: Some(side),
    };
    (Runnable(Some(task)), handle)
}

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn failed_repoll_keeps_the_old_waker_until_the_output_is_destroyed() {
    use std::sync::mpsc;
    use std::time::Duration;
    struct Never;
    impl Schedule for Never {
        fn schedule(_: Runnable<Self>) {
            unreachable!()
        }
    }
    struct Old(mpsc::Sender<()>);
    impl Wake for Old {
        fn wake(self: Arc<Self>) {
            panic!("the repoll disarmed the old waker")
        }
    }
    impl Drop for Old {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    struct Output(mpsc::Receiver<()>, mpsc::Sender<bool>);
    impl Drop for Output {
        fn drop(&mut self) {
            let _ = self
                .1
                .send(self.0.try_recv() == Err(mpsc::TryRecvError::Empty));
        }
    }
    let (tx, rx) = mpsc::channel();
    let (report, order) = mpsc::channel();
    let future = std::future::ready(Output(rx, report));
    let (cells, token) = Cells::new(Stage::Future(future), None);
    let task = Arc::new(Task::<_, Output, _> {
        header: Never,
        cells,
    });
    let side = task.cells.side(token);
    let old = Waker::from(Arc::new(Old(tx)));
    let Waited::Pending(side, None) = task.cells.wait(side, |_| false, || Ok::<_, ()>(old)) else {
        panic!("first poll did not arm")
    };
    // This is the error returned by the clone closure in Join::join. No raw waker needed.
    let Waited::Failed(side, ()) = task.cells.wait(side, |_| false, || Err(())) else {
        panic!("failed clone lost the handle")
    };
    assert!(Runnable(Some(task.clone())).run().is_none());
    task.detach(side);
    assert_eq!(order.recv_timeout(Duration::from_secs(5)), Ok(true));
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
    /// Destroy the future, publish the result and deliver it.
    fn finish(
        &self,
        mut running: Running<'_, Stage<F, K>, Option<Waker>>,
        mut result: Result<K, JoinError>,
    ) {
        // Assigning drops the future in place.
        let destroyed = catch_unwind(AssertUnwindSafe(|| {
            running.with(|stage| *stage = Stage::Empty)
        }));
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
        let store = || later = self.header.finished();
        let (waker, stage) = running.end(Stage::Output(result), store);
        // Each of these can block. Whoever waits for this task comes first, then those who wait for
        // its place, and then the output that nobody waits for.
        if let Some(waker) = waker {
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

    fn kind(&self) -> &'static str {
        std::any::type_name::<F>()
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
            self.finish(running, Err(self.header.aborted()));
            return None;
        }
        // Only successful Begin, never a cancellation turn. The header type is
        // static, so the compiler can discard this for other schedulers.
        #[cfg(feature = "counters")]
        let _measurement = crate::metrics::poll(&self.header);
        let waker = Waker::from(self.clone());
        let mut context = Context::from_waker(&waker);
        let poll = || {
            running.with(|stage| match stage {
                // SAFETY: the future lies in an Arc and is dropped where it is, in `finish` or
                // with the task.
                Stage::Future(future) => unsafe { Pin::new_unchecked(future) }.poll(&mut context),
                _ => broken(),
            })
        };
        let polled = crate::runtime::with_original(&self.header, &waker, || {
            catch_unwind(AssertUnwindSafe(poll))
        });
        #[cfg(feature = "metric-times")]
        crate::metrics::end_turn(_measurement);
        match polled {
            Ok(Poll::Pending) => {
                let kept = running.pause();
                return kept.then(|| Runnable(Some(self)));
            }
            Ok(Poll::Ready(output)) => self.finish(running, Ok(K::keep(output))),
            Err(panic) => {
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
/// Dropping the last one runs no code of a user. The contracts in `rights` say who gets the future,
/// the output and the waker, so the cells are empty by then.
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
    fn join(
        &self,
        waker: &Waker,
        side: &mut Option<Side<Option<Waker>>>,
    ) -> Poll<Result<F::Output, JoinError>> {
        let own = side.take().unwrap_or_else(|| broken());
        // `will_wake` is no code of a user. `clone` is, so it runs outside the access, and its
        // panic keeps the handle whole.
        let same = |old: &Waker| old.will_wake(waker);
        let clone = || catch_unwind(AssertUnwindSafe(|| waker.clone()));
        match self.cells.wait(own, same, clone) {
            Waited::Pending(armed, old) => {
                discard(old);
                *side = Some(armed);
                Poll::Pending
            }
            Waited::Ready(stage, old, left) => {
                discard(old);
                discard(left);
                Poll::Ready(output(stage))
            }
            Waited::Failed(kept, panic) => {
                *side = Some(kept);
                resume_unwind(panic);
            }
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
        match self.cells.forget(side.take()?) {
            Ok((kept, waker)) => {
                *side = Some(kept);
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
    fn join(&self, _: &Waker, _: &mut Option<Side<Option<Waker>>>) -> Poll<Result<T, JoinError>> {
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
