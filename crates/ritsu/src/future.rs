//! Waiting for several futures within one task.
//!
//! | Use | To |
//! | --- | --- |
//! | [`race`], [`either`], [`select`], [`select!`](crate::select!) | Take the first result |
//! | [`join`], [`try_join`], [`join!`](crate::join!) | Wait for a fixed number of futures |
//! | [`join_all`], [`try_join_all`], [`race_all`] | Do the same for a collection |
//! | [`FutureSet`], [`OrderedSet`], [`buffered`] | Add futures over time or limit their number |
//! | [`shared`] | Let several tasks wait for one future |
//!
//! Nothing here starts a task, so the futures can borrow local values and need not be
//! `Send`. They take turns in the polling task. For work that uses the processor, spawn
//! tasks instead.
//!
//! Dropping a combinator drops the futures and results it owns. Borrowed futures
//! and other clones of `Shared` survive. Work already handed to the system or a
//! blocking thread can still take effect.
//!
//! Unless stated otherwise, do not poll a future again after it completed. It then
//! panics or stays pending.
use std::{
    convert::Infallible,
    future::{Future, IntoFuture},
    num::NonZeroUsize,
    pin::Pin,
    task::{Context, Poll},
};

mod pair;
mod set;
mod shared;
pub(crate) use pair::{map, then};
pub(crate) use set::Member;
/// The primitives whose interleavings Loom explores. The Loom tests compile
/// `set` and `shared` unchanged against their own version of this module.
mod sync {
    pub(super) use crate::sys::sync::{atomic::AtomicBool, Mutex};
}
pub use set::{FutureSet, Key, OrderedSet};
pub use shared::{shared, Shared};

/// Return the output of the future that completes first, and drop the other one
/// before that.
///
/// `left` is polled first and wins if both are ready. Use [`either`] for different
/// output types.
///
/// ```
/// use ritsu::{future::race, time::sleep, LocalExecutor};
/// use std::time::Duration;
///
/// let quick = async { "quick" };
/// let slow = async {
///     sleep(Duration::from_secs(60)).await;
///     "slow"
/// };
/// assert_eq!(LocalExecutor::new().run_until(race(slow, quick)), "quick");
/// ```
///
/// The order is fixed. If the left future never completes but spends the
/// cooperative budget of every poll, operations on the right that need
/// budget starve. Put such a future on the right.
pub fn race<T>(
    left: impl Future<Output = T>,
    right: impl Future<Output = T>,
) -> impl Future<Output = T> {
    pair::Race::new(left, right, |output| output, |output| output)
}

/// Run both futures until both succeed or one fails.
///
/// ```
/// use ritsu::{future::try_join, LocalExecutor};
///
/// let run = |a, b| LocalExecutor::new().run_until(try_join(async move { a }, async move { b }));
/// assert_eq!(run(Ok::<_, &str>(1), Ok("two")), Ok((1, "two")));
/// assert_eq!(run(Ok(1), Err("failed")), Err("failed"));
/// ```
///
/// The side that is polled first alternates, starting with the left, so
/// neither can use up the cooperative budget of the other. Each future is
/// dropped as soon as it completes. The first observed error drops the
/// sibling and any completed value before this returns.
pub fn try_join<A, B, E>(
    left: impl Future<Output = Result<A, E>>,
    right: impl Future<Output = Result<B, E>>,
) -> impl Future<Output = Result<(A, B), E>> {
    pair::Join::new(left, right)
}

/// Wait for both futures and return their outputs in argument order. They take
/// turns, and each is dropped as soon as it completes, as in [`try_join`].
pub fn join<A, B>(
    left: impl Future<Output = A>,
    right: impl Future<Output = B>,
) -> impl Future<Output = (A, B)> {
    let both = pair::Join::new(map(left, Ok::<_, Infallible>), map(right, Ok));
    map(both, |Ok(pair)| pair)
}

include!("future_steps.rs");

/// Run all futures of an iterator, at most `limit` at the same time, and return
/// their outputs in input order.
///
/// The next future is taken from the iterator when one completes. All outputs are
/// kept until the end. For input without an end, use
/// [`Stream::buffered`](crate::stream::Stream::buffered).
pub async fn buffered<I, F>(input: I, limit: NonZeroUsize) -> Vec<F::Output>
where
    I: IntoIterator<Item = F>,
    F: Future,
{
    let mut rest = input.into_iter().fuse();
    let mut active = FutureSet::new();
    let mut results = crate::runtime::Collected(Vec::new());
    loop {
        while active.len() < limit.get() {
            let Some(next) = rest.next() else { break };
            let key = active.push(next);
            debug_assert_eq!(key.0, results.0.len() as u64);
            results.0.push(None);
        }
        let Some((key, value)) = active.next_with_key().await else {
            break;
        };
        assert!(store_result(&mut results.0[key.0 as usize], value));
    }
    results.into_vec().into_iter().map(Option::unwrap).collect()
}

/// One of two values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Either<A, B> {
    /// The first alternative.
    Left(A),
    /// The second alternative.
    Right(B),
}

/// Like [race] for different output types. Poll left before right and drop
/// the losing future before returning.
pub fn either<A, B>(
    left: impl Future<Output = A>,
    right: impl Future<Output = B>,
) -> impl Future<Output = Either<A, B>> {
    pair::Race::new(left, right, Either::Left, Either::Right)
}

/// Wait for either future and return the unfinished loser with the output.
/// Left is polled first and wins ties, with the caveat of [race]. The winner is dropped before this
/// returns. Dropping the select drops both futures if passed by value.
///
/// Both futures must be `Unpin`. Wrap others in [Box::pin], or in
/// [pin!](std::pin::pin) to keep the loser borrowed.
pub async fn select<A, B>(mut left: A, mut right: B) -> Either<(A::Output, B), (B::Output, A)>
where
    A: Future + Unpin,
    B: Future + Unpin,
{
    match either(&mut left, &mut right).await {
        Either::Left(value) => Either::Left((value, right)),
        Either::Right(value) => Either::Right((value, left)),
    }
}

/// Return the first output from a collection, or None if it is empty.
/// The first polls follow input order, later ones follow wake order. All
/// losers are dropped in input order before this returns.
pub async fn race_all<I>(input: I) -> Option<<I::Item as Future>::Output>
where
    I: IntoIterator,
    I::Item: Future,
{
    let mut children: FutureSet<_> = input.into_iter().collect();
    children.next().await
}

/// Run all futures of a collection at the same time and return their outputs in
/// input order. Use [`buffered`] to limit how many run at once.
///
/// Dropping this drops the unfinished futures and the collected outputs. If one of
/// them panics while it is dropped, the others are still dropped.
///
/// ```
/// use ritsu::{future::join_all, LocalExecutor};
///
/// let squares = join_all((1..=3).map(|n| async move { n * n }));
/// assert_eq!(LocalExecutor::new().run_until(squares), [1, 4, 9]);
/// ```
pub async fn join_all<I>(input: I) -> Vec<<I::Item as Future>::Output>
where
    I: IntoIterator,
    I::Item: Future,
{
    let children = input
        .into_iter()
        .map(|child| async { Ok::<_, std::convert::Infallible>(child.await) });
    let Ok(outputs) = try_join_all(children).await;
    outputs
}

/// Like [`join_all`] for futures that can fail. The first error drops all other
/// futures and the collected values, and is then returned.
pub async fn try_join_all<I, T, E>(input: I) -> Result<Vec<T>, E>
where
    I: IntoIterator,
    I::Item: Future<Output = Result<T, E>>,
{
    let mut children: FutureSet<_> = input.into_iter().collect();
    let mut outputs = crate::runtime::Collected((0..children.len()).map(|_| None).collect());
    while let Some((key, output)) = children.next_with_key().await {
        assert!(store_result(&mut outputs.0[key.0 as usize], output?));
    }
    Ok(outputs.into_vec().into_iter().map(Option::unwrap).collect())
}

pin_project_lite::pin_project! {
    /// A future that stays pending after it completes. See [fuse].
    pub struct Fuse<F> {
        #[pin]
        inner: Option<F>,
    }
}

/// Make a future safe to poll after completion. The inner future is dropped
/// as soon as it completes. Further polls are pending and register no waker,
/// so a finished branch never wins a later [select].
pub fn fuse<F: Future>(future: F) -> Fuse<F> {
    Fuse {
        inner: Some(future),
    }
}

impl<F> Fuse<F> {
    /// A fuse that never completes, for a branch that is disabled.
    pub fn terminated() -> Self {
        Self { inner: None }
    }
    /// True once the output was returned.
    pub fn is_terminated(&self) -> bool {
        self.inner.is_none()
    }
}

impl<F: Future> Future for Fuse<F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let mut inner = self.project().inner;
        let Some(future) = inner.as_mut().as_pin_mut() else {
            return Poll::Pending;
        };
        let output = std::task::ready!(future.poll(cx));
        inner.set(None);
        Poll::Ready(output)
    }
}

pin_project_lite::pin_project! {
    /// One branch of [join!](crate::join!). It keeps the output and drops
    /// the future.
    #[doc(hidden)]
    pub struct __JoinBranch<F: Future> {
        #[pin]
        future: Fuse<F>,
        // An abandoned output must not interrupt cleanup of its siblings.
        output: Member<F::Output>,
    }
}
#[doc(hidden)]
pub fn __join_branch<F: IntoFuture>(future: F) -> __JoinBranch<F::IntoFuture> {
    __JoinBranch {
        future: fuse(future.into_future()),
        output: Member(None),
    }
}
impl<F: Future> __JoinBranch<F> {
    #[doc(hidden)]
    pub fn __take(self: Pin<&mut Self>) -> F::Output {
        self.project()
            .output
            .0
            .take()
            .expect("the branch completed")
    }
}
impl<F: Future> Future for __JoinBranch<F> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.project();
        if this.output.0.is_none() {
            this.output.0 = Some(std::task::ready!(this.future.poll(cx)));
        }
        Poll::Ready(())
    }
}

/// Poll all branches once, beginning with number `first`.
#[doc(hidden)]
pub fn __poll_join(
    first: usize,
    branches: &mut [Pin<&mut dyn Future<Output = ()>>],
    cx: &mut Context<'_>,
) -> Poll<()> {
    let (before, after) = branches.split_at_mut(first % branches.len());
    let mut done = true;
    for branch in after.iter_mut().chain(before) {
        done &= branch.as_mut().poll(cx).is_ready();
    }
    if done {
        Poll::Ready(())
    } else {
        Poll::Pending
    }
}

/// Run several futures on this task and return a flat tuple of outputs.
///
/// The first branch to be polled rotates with every poll, so one that spends
/// the cooperative budget cannot starve the others. Start with `biased;` to
/// always poll in argument order. Then a branch that uses up every budget
/// can starve the ones after it.
///
/// Each future is dropped as soon as it completes. Dropping the enclosing
/// future drops the unfinished ones and collected outputs.
///
/// ```
/// # ritsu::LocalExecutor::new().run_until(async {
/// let (a, b, c) = ritsu::join!(async { 1 }, async { "two" }, async { 3.0 });
/// assert_eq!((a, b, c), (1, "two", 3.0));
/// # });
/// ```
#[macro_export]
macro_rules! join {
    // Pin one branch per step. Hygiene gives each step a distinct `branch`.
    (@pin $step:literal [$($branch:ident)*]) => {{
        let mut first = 0usize;
        ::std::future::poll_fn(|cx| {
            let polled = $crate::future::__poll_join(first, &mut [$($branch.as_mut()),*], cx);
            first = first.wrapping_add($step);
            polled
        })
        .await;
        ($($branch.as_mut().__take(),)*)
    }};
    (@pin $step:literal [$($pinned:ident)*] $future:expr $(, $($rest:tt)*)?) => {{
        let mut branch = ::std::pin::pin!($crate::future::__join_branch($future));
        $crate::join!(@pin $step [$($pinned)* branch] $($($rest)*)?)
    }};
    (@ $($invalid:tt)*) => { ::std::compile_error!("expected futures separated by commas") };
    (biased; $($futures:tt)+) => { $crate::join!(@pin 0 [] $($futures)+) };
    ($($futures:tt)+) => { $crate::join!(@pin 1 [] $($futures)+) };
}

/// One branch of [select!](crate::select!). None means that the branch is
/// disabled, by its guard or because the output does not match its pattern.
#[doc(hidden)]
pub fn __branch<F: IntoFuture>(
    enabled: bool,
    future: F,
    matches: impl FnOnce(&F::Output) -> bool,
) -> impl Future<Output = Option<F::Output>> {
    pair::Branch::new(enabled, future, matches)
}

/// Combine a branch with the ones below it. None means all are disabled.
#[doc(hidden)]
pub fn __first_match<A, B>(
    branch: impl Future<Output = Option<A>>,
    rest: impl Future<Output = Option<B>>,
) -> impl Future<Output = Option<Either<A, B>>> {
    pair::FirstMatch::new(branch, rest)
}

/// Wait for the first of several futures whose output matches its pattern,
/// then run its handler.
///
/// ```text
/// select! {
///     <pattern> = <future> (, if <condition>)? => <handler>,
///     ...
///     (else => <expression>)?
/// }
/// ```
///
/// All conditions are evaluated first, from top to bottom. Then all future
/// expressions are evaluated, also those of disabled branches, but disabled
/// futures are never polled. If an output does not match its pattern, the
/// output is dropped, the branch is disabled and the others go on. If every
/// branch is disabled, the `else` expression runs.
///
/// Branches are polled from top to bottom, so earlier ones win ties. This is
/// `biased;` in Tokio, which is accepted here and changes nothing. A future
/// that spends every cooperative budget without completing starves the
/// branches below it. Put shutdown before a busy branch. When two data
/// branches must both make progress, bound each turn and put the last winner
/// second on the next turn (for example, by swapping the arguments to
/// [`race`]). All futures are dropped before a handler or `else` starts. Handlers can
/// therefore use values the futures borrowed, and can use `.await`, `?`,
/// `break` and `return`. A block handler needs no comma.
///
/// A loser may lose progress, so pass `&mut future` in a loop unless the
/// operation is safe to restart. Each use of the macro enables all branches
/// again. Use a condition or [Fuse](crate::future::Fuse) for a future that
/// must not be polled after completion.
///
/// Patterns are first tested by reference. A binding below the top level
/// must therefore not use `mut`, `ref` or `&`, unless the bound value is
/// `Copy`. Bind the plain name and rebind it in the handler.
///
/// # Panics
/// Panics if every branch is disabled and there is no `else`.
///
/// ```
/// # ritsu::LocalExecutor::new().run_until(async {
/// let (tx, rx) = ritsu::channel::bounded(2);
/// tx.try_send(7).unwrap();
/// drop(tx);
/// let mut paused = false;
/// let mut sum = 0;
/// loop {
///     ritsu::select! {
///         Ok(message) = rx.recv(), if !paused => {
///             sum += message;
///             paused = true;
///         }
///         () = std::future::ready(()), if paused => paused = false,
///         else => break,
///     }
/// }
/// assert_eq!(sum, 7);
/// # });
/// ```
#[macro_export]
macro_rules! select {
    // Parse one branch per step. Each step stores its condition in a local
    // variable that is distinct by hygiene.
    (@parse [$($branches:tt)*]) => {
        $crate::select!(@run [$($branches)*]
            ::std::panic!("all branches are disabled and there is no else branch"))
    };
    (@parse [$($branches:tt)*] else => $otherwise:expr $(,)?) => {
        $crate::select!(@run [$($branches)*] $otherwise)
    };
    (@parse $branches:tt $output:pat = $future:expr, if $condition:expr => $handler:block, $($rest:tt)*) => {
        $crate::select!(@add $branches ($output = $future, if $condition => $handler) $($rest)*)
    };
    (@parse $branches:tt $output:pat = $future:expr, if $condition:expr => $handler:block $($rest:tt)*) => {
        $crate::select!(@add $branches ($output = $future, if $condition => $handler) $($rest)*)
    };
    (@parse $branches:tt $output:pat = $future:expr, if $condition:expr => $handler:expr $(, $($rest:tt)*)?) => {
        $crate::select!(@add $branches ($output = $future, if $condition => $handler) $($($rest)*)?)
    };
    (@parse $branches:tt $output:pat = $future:expr => $handler:block, $($rest:tt)*) => {
        $crate::select!(@add $branches ($output = $future, if true => $handler) $($rest)*)
    };
    (@parse $branches:tt $output:pat = $future:expr => $handler:block $($rest:tt)*) => {
        $crate::select!(@add $branches ($output = $future, if true => $handler) $($rest)*)
    };
    (@parse $branches:tt $output:pat = $future:expr => $handler:expr $(, $($rest:tt)*)?) => {
        $crate::select!(@add $branches ($output = $future, if true => $handler) $($($rest)*)?)
    };
    (@add [$($branches:tt)*] ($output:pat = $future:expr, if $condition:expr => $handler:expr) $($rest:tt)*) => {{
        let enabled: bool = $condition;
        $crate::select!(@parse
            [$($branches)* ($output = $future, if enabled => $handler)] $($rest)*)
    }};

    (@run [$($branches:tt)*] $otherwise:expr) => {{
        let selected = $crate::select!(@future $($branches)*).await;
        match selected {
            ::std::option::Option::Some(selected) => {
                $crate::select!(@handle selected; $($branches)*)
            }
            ::std::option::Option::None => $otherwise,
        }
    }};
    (@future) => {
        ::std::future::ready(::std::option::Option::None::<::std::convert::Infallible>)
    };
    (@future ($output:pat = $future:expr, if $enabled:ident => $handler:expr) $($rest:tt)*) => {
        $crate::future::__first_match(
            $crate::future::__branch($enabled, $future, |output| {
                #[allow(unused_variables, unused_mut, unreachable_patterns)]
                #[allow(clippy::match_like_matches_macro, clippy::redundant_pattern)]
                match output {
                    $output => true,
                    _ => false,
                }
            }),
            $crate::select!(@future $($rest)*),
        )
    };
    (@handle $selected:expr;) => { match $selected {} };
    (@handle $selected:expr; ($output:pat = $future:expr, if $enabled:ident => $handler:expr) $($rest:tt)*) => {
        match $selected {
            $crate::future::Either::Left($output) => $handler,
            #[allow(unreachable_patterns)]
            $crate::future::Either::Left(_) => ::std::unreachable!("the pattern matched before"),
            $crate::future::Either::Right(selected) => {
                $crate::select!(@handle selected; $($rest)*)
            }
        }
    };
    (@ $($invalid:tt)*) => {
        ::std::compile_error!("expected `pattern = future => handler,` with an optional `, if condition` before `=>`, or a final `else => expression`")
    };
    (biased; $($branches:tt)+) => { $crate::select!(@parse [] $($branches)+) };
    ($($branches:tt)+) => { $crate::select!(@parse [] $($branches)+) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use std::task::Waker;

    #[test]
    fn removed_children_leave_the_ready_queue() {
        let mut cx = Context::from_waker(Waker::noop());
        let mut set = FutureSet::new();
        for _ in 0..100 {
            let key = set.push(std::future::ready(()));
            drop(set.remove(key));
            assert_eq!(set.poll_next(&mut cx), Poll::Ready(None));
        }
        assert_eq!(set.queued(), 0);
        // With live siblings and no polls, stale entries stay bounded.
        for _ in 0..10 {
            set.push(std::future::ready(()));
        }
        for _ in 0..100 {
            let key = set.push(std::future::ready(()));
            drop(set.remove(key));
        }
        assert!(set.queued() <= 2 * set.len() + 1, "{}", set.queued());
        // A wake after completion queues nothing that would stay.
        let waker = std::cell::RefCell::new(None);
        let mut late = FutureSet::new();
        late.push(poll_fn(|cx| {
            *waker.borrow_mut() = Some(cx.waker().clone());
            Poll::Ready(())
        }));
        assert_eq!(late.poll_next(&mut cx), Poll::Ready(Some(())));
        waker.borrow_mut().take().unwrap().wake();
        assert_eq!(late.queued(), 0);
    }
}
