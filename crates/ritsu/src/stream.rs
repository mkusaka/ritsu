//! Values that arrive one after the other.
//!
//! ```
//! use ritsu::{channel::mpsc, stream::{self, Stream}, LocalExecutor};
//!
//! let (tx, rx) = mpsc::unbounded();
//! for n in 1..=5 {
//!     tx.try_send(n).unwrap();
//! }
//! // The stream ends once all senders are gone.
//! drop(tx);
//!
//! let odd = stream::from_single_receiver(rx).filter(|n| n % 2 == 1).map(|n| n * 10);
//! LocalExecutor::new().run_until(async {
//!     let mut odd = std::pin::pin!(odd);
//!     while let Some(n) = odd.next().await {
//!         assert!([10, 30, 50].contains(&n));
//!     }
//! });
//! ```
//!
//! Start with [`iter`], [`unfold`] or one of the `from_` functions for channels. No
//! stream starts a task. Dropping a stream drops the work it has started. Dropping a
//! pending [`Stream::next`] loses nothing, since the stream keeps its progress.
//!
//! [`Stream`] has the same shape as the trait of `futures-core` but is a type of its
//! own. [`poll_fn`] converts in both directions with one line.
use crate::{
    channel::{self, broadcast, priority, rendezvous, watch},
    coop::poll_checkpoint,
    future::{FutureSet, OrderedSet},
    time::{Clock, Elapsed, Monotonic},
};
use pin_project_lite::pin_project;
use std::{
    future::Future,
    num::NonZeroUsize,
    pin::Pin,
    sync::Arc,
    task::{ready, Context, Poll},
    time::{Duration, Instant},
};

/// A sequence of values that become available over time.
pub trait Stream {
    /// The type of each element.
    type Item;

    /// Poll for the next element. `Ready(None)` ends the stream. Do not poll
    /// again after that unless the implementation allows it.
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>>;

    /// Give up a place in a queue shared with other consumers.
    ///
    /// A pending receiver can be the one selected for the next value. If its
    /// task stops polling, other receivers miss that wake. Dropping a
    /// [next](Self::next) that was polled calls this. Call it yourself after
    /// [poll_next](Self::poll_next) if the stream will stay idle, also if it
    /// returned an element, since a buffer or a timeout can still wait for its
    /// source then. No element or other progress is lost, and the next poll
    /// queues again.
    ///
    /// The default does nothing. Adapters forward to their source.
    fn release(self: Pin<&mut Self>) {}

    /// Wait for the next element. Dropping the returned future keeps the
    /// stream and any partial progress, and [releases](Self::release) its
    /// place in a shared queue. Pin a stream that is not `Unpin`
    /// with [pin!](std::pin::pin) or [Box::pin] first.
    fn next(&mut self) -> Next<'_, Self>
    where
        Self: Sized + Unpin,
    {
        Next {
            stream: self,
            polled: false,
        }
    }

    /// Transform each element.
    fn map<T, F: FnMut(Self::Item) -> T>(self, f: F) -> Map<Self, F>
    where
        Self: Sized,
    {
        Map { stream: self, f }
    }

    /// Keep elements that satisfy a predicate. Each rejected element spends
    /// one unit of the cooperative budget.
    fn filter<F: FnMut(&Self::Item) -> bool>(self, f: F) -> Filter<Self, F>
    where
        Self: Sized,
    {
        Filter { stream: self, f }
    }

    /// Transform each element with a future, one at a time. An unfinished
    /// future stays in the stream when `next` is dropped.
    fn then<Fut: Future, F: FnMut(Self::Item) -> Fut>(self, f: F) -> Then<Self, Fut, F>
    where
        Self: Sized,
    {
        Then {
            stream: self,
            pending: None,
            f,
        }
    }

    /// End after `n` elements without polling the source again.
    fn take(self, n: usize) -> Take<Self>
    where
        Self: Sized,
    {
        Take {
            stream: self,
            left: n,
        }
    }

    /// Group elements into vectors of `size`. The last one can be shorter.
    /// A partial group stays in the stream when `next` is dropped.
    fn chunks(self, size: NonZeroUsize) -> Chunks<Self>
    where
        Self: Sized,
    {
        Chunks {
            stream: self,
            items: crate::runtime::Collected(Vec::new()),
            size,
            ended: false,
        }
    }

    /// Run up to `limit` element futures at once and yield outputs in
    /// completion order. Dropping the stream drops running futures.
    fn buffer_unordered(self, limit: NonZeroUsize) -> BufferUnordered<Self>
    where
        Self: Sized,
        Self::Item: Future,
    {
        BufferUnordered {
            stream: self,
            active: FutureSet::new(),
            limit,
            ended: false,
            source_first: true,
        }
    }

    /// Run up to `limit` element futures at once and yield outputs in input
    /// order. Outputs waiting for an earlier element count toward the limit.
    /// Dropping the stream drops running futures and waiting outputs.
    fn buffered(self, limit: NonZeroUsize) -> Buffered<Self>
    where
        Self: Sized,
        Self::Item: Future,
    {
        Buffered {
            stream: self,
            active: OrderedSet::new(limit),
            ended: false,
            source_first: true,
        }
    }

    /// Run `f` for every element with at most `limit` calls in progress.
    /// Dropping the returned future drops the stream and running calls.
    fn for_each_concurrent<Fut, F>(self, limit: NonZeroUsize, f: F) -> ForEachConcurrent<Self, F>
    where
        Self: Sized,
        Fut: Future<Output = ()>,
        F: FnMut(Self::Item) -> Fut,
        Map<Self, F>: Stream<Item = Fut>,
    {
        ForEachConcurrent {
            running: self.map(f).buffer_unordered(limit),
        }
    }

    /// Limit the wait for each element. See [timeout_with](Self::timeout_with).
    fn timeout(self, limit: Duration) -> Timeout<Self, Monotonic>
    where
        Self: Sized,
    {
        self.timeout_with(Monotonic::new(), limit)
    }

    /// Limit the wait for each element on the given clock.
    ///
    /// The wait starts at the first poll for an element, so time between
    /// elements is free. Expiry yields `Err(Elapsed)` and keeps the source
    /// and its progress. The next poll starts a new wait. An element that is
    /// ready together with the timer wins.
    fn timeout_with<C: Clock>(self, clock: C, limit: Duration) -> Timeout<Self, C>
    where
        Self: Sized,
    {
        Timeout {
            stream: self,
            timer: None,
            clock,
            limit,
            over: false,
        }
    }

    /// Append all elements to a new vector. Dropping the returned future
    /// drops the stream and the elements collected so far.
    fn collect(self) -> Collect<Self>
    where
        Self: Sized,
    {
        Collect {
            stream: self,
            items: crate::runtime::Collected(Vec::new()),
        }
    }
}

// The futures below are named types. An opaque return type in the trait
// would hide whether they are Send when the stream itself is opaque.

/// See [Stream::next].
#[must_use = "futures do nothing unless polled"]
pub struct Next<'a, S: Stream + Unpin> {
    stream: &'a mut S,
    polled: bool,
}
impl<S: Stream + Unpin> Future for Next<'_, S> {
    type Output = Option<S::Item>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        self.polled = true;
        Pin::new(&mut *self.stream).poll_next(cx)
    }
}
impl<S: Stream + Unpin> Drop for Next<'_, S> {
    fn drop(&mut self) {
        if self.polled {
            Pin::new(&mut *self.stream).release();
        }
    }
}

pin_project! {
    /// See [Stream::collect].
    #[must_use = "futures do nothing unless polled"]
    pub struct Collect<S: Stream> {
        #[pin]
        stream: S,
        items: crate::runtime::Collected<S::Item>,
    }
}
impl<S: Stream> Future for Collect<S> {
    type Output = Vec<S::Item>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Vec<S::Item>> {
        let mut this = self.project();
        loop {
            ready!(poll_checkpoint(cx));
            match ready!(this.stream.as_mut().poll_next(cx)) {
                Some(item) => this.items.0.push(item),
                None => return Poll::Ready(std::mem::take(&mut this.items.0)),
            }
        }
    }
}

pin_project! {
    /// See [Stream::for_each_concurrent].
    #[must_use = "futures do nothing unless polled"]
    pub struct ForEachConcurrent<S, F>
    where
        Map<S, F>: Stream,
    {
        #[pin]
        running: BufferUnordered<Map<S, F>>,
    }
}
impl<S, F> Future for ForEachConcurrent<S, F>
where
    Map<S, F>: Stream<Item: Future>,
{
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut running = self.project().running;
        // The set of running futures spends the cooperative budget.
        while ready!(running.as_mut().poll_next(cx)).is_some() {}
        Poll::Ready(())
    }
}

impl<S: Stream + Unpin + ?Sized> Stream for &mut S {
    type Item = S::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        Pin::new(&mut **self.get_mut()).poll_next(cx)
    }
    fn release(self: Pin<&mut Self>) {
        Pin::new(&mut **self.get_mut()).release();
    }
}
impl<S: Stream + Unpin + ?Sized> Stream for Box<S> {
    type Item = S::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        Pin::new(&mut **self.get_mut()).poll_next(cx)
    }
    fn release(self: Pin<&mut Self>) {
        Pin::new(&mut **self.get_mut()).release();
    }
}
impl<P> Stream for Pin<P>
where
    P: std::ops::DerefMut<Target: Stream>,
{
    type Item = <P::Target as Stream>::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.as_deref_mut().poll_next(cx)
    }
    fn release(self: Pin<&mut Self>) {
        self.as_deref_mut().release();
    }
}

pin_project! {
    /// See [Stream::map].
    pub struct Map<S, F> {
        #[pin]
        stream: S,
        f: F,
    }
}
impl<S: Stream, T, F: FnMut(S::Item) -> T> Stream for Map<S, F> {
    type Item = T;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let this = self.project();
        this.stream.poll_next(cx).map(|item| item.map(this.f))
    }
}

pin_project! {
    /// See [Stream::filter].
    pub struct Filter<S, F> {
        #[pin]
        stream: S,
        f: F,
    }
}
impl<S: Stream, F: FnMut(&S::Item) -> bool> Stream for Filter<S, F> {
    type Item = S::Item;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        loop {
            match ready!(this.stream.as_mut().poll_next(cx)) {
                Some(item) if !(this.f)(&item) => drop(item),
                next => return Poll::Ready(next),
            }
            ready!(poll_checkpoint(cx));
        }
    }
}

pin_project! {
    /// See [Stream::then].
    pub struct Then<S, Fut, F> {
        #[pin]
        pending: Option<Fut>,
        #[pin]
        stream: S,
        f: F,
    }
}
impl<S: Stream, Fut: Future, F: FnMut(S::Item) -> Fut> Stream for Then<S, Fut, F> {
    type Item = Fut::Output;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Fut::Output>> {
        let mut this = self.project();
        loop {
            if let Some(future) = this.pending.as_mut().as_pin_mut() {
                let output = ready!(future.poll(cx));
                this.pending.set(None);
                return Poll::Ready(Some(output));
            }
            match ready!(this.stream.as_mut().poll_next(cx)) {
                Some(item) => this.pending.set(Some((this.f)(item))),
                None => return Poll::Ready(None),
            }
        }
    }
}

pin_project! {
    /// See [Stream::take].
    pub struct Take<S> {
        #[pin]
        stream: S,
        left: usize,
    }
}
impl<S: Stream> Stream for Take<S> {
    type Item = S::Item;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.project();
        if *this.left == 0 {
            return Poll::Ready(None);
        }
        let next = ready!(this.stream.poll_next(cx));
        *this.left = if next.is_some() { *this.left - 1 } else { 0 };
        Poll::Ready(next)
    }
}

pin_project! {
    /// See [Stream::chunks].
    pub struct Chunks<S: Stream> {
        #[pin]
        stream: S,
        items: crate::runtime::Collected<S::Item>,
        size: NonZeroUsize,
        ended: bool,
    }
}
impl<S: Stream> Stream for Chunks<S> {
    type Item = Vec<S::Item>;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Vec<S::Item>>> {
        let mut this = self.project();
        while !*this.ended && this.items.0.len() < this.size.get() {
            ready!(poll_checkpoint(cx));
            match ready!(this.stream.as_mut().poll_next(cx)) {
                Some(item) => this.items.0.push(item),
                None => *this.ended = true,
            }
        }
        let items = std::mem::take(&mut this.items.0);
        Poll::Ready((!items.is_empty()).then_some(items))
    }
}

pin_project! {
    /// See [Stream::buffer_unordered].
    pub struct BufferUnordered<S: Stream> {
        active: FutureSet<S::Item>,
        #[pin]
        stream: S,
        limit: NonZeroUsize,
        ended: bool,
        source_first: bool,
    }
}
impl<S: Stream<Item: Future>> Stream for BufferUnordered<S> {
    type Item = <S::Item as Future>::Output;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let mut this = self.project();
        // Either side can spend the whole budget of a poll. Let them take
        // turns to go first, so neither starves the other.
        let source_first = std::mem::replace(this.source_first, !*this.source_first);
        if !source_first {
            if let Poll::Ready(Some(output)) = this.active.poll_next(cx) {
                return Poll::Ready(Some(output));
            }
        }
        while !*this.ended && this.active.len() < this.limit.get() {
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(future)) => drop(this.active.push(future)),
                Poll::Ready(None) => *this.ended = true,
                Poll::Pending => break,
            }
        }
        match ready!(this.active.poll_next(cx)) {
            // The source is pending and has registered the waker.
            None if !*this.ended => Poll::Pending,
            next => Poll::Ready(next),
        }
    }
}

pin_project! {
    /// See [Stream::buffered].
    pub struct Buffered<S: Stream>
    where
        S::Item: Future,
    {
        active: OrderedSet<S::Item>,
        #[pin]
        stream: S,
        ended: bool,
        source_first: bool,
    }
}
impl<S: Stream<Item: Future>> Stream for Buffered<S> {
    type Item = <S::Item as Future>::Output;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let mut this = self.project();
        // Either side can spend the whole budget of a poll. Let them take
        // turns to go first, so neither starves the other.
        let source_first = std::mem::replace(this.source_first, !*this.source_first);
        if !source_first {
            if let Poll::Ready(Some(output)) = this.active.poll_next(cx) {
                return Poll::Ready(Some(output));
            }
        }
        while !*this.ended && !this.active.is_full() {
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(future)) => assert!(this.active.try_push(future).is_ok()),
                Poll::Ready(None) => *this.ended = true,
                Poll::Pending => break,
            }
        }
        match ready!(this.active.poll_next(cx)) {
            None if !*this.ended => Poll::Pending,
            next => Poll::Ready(next),
        }
    }
}

pin_project! {
    /// See [Stream::timeout_with].
    pub struct Timeout<S, C: Clock> {
        #[pin]
        stream: S,
        #[pin]
        timer: Option<C::Sleep>,
        clock: C,
        limit: Duration,
        // The time is up, and the source has one more poll.
        over: bool,
    }
}
impl<S: Stream, C: Clock> Stream for Timeout<S, C> {
    type Item = Result<S::Item, Elapsed>;
    fn release(self: Pin<&mut Self>) {
        self.project().stream.release();
    }
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let mut this = self.project();
        let last = std::mem::take(this.over);
        // Without budget a source yields, whether or not it has an element.
        let spent = crate::coop::exhausted() && !last;
        if let Poll::Ready(next) = this.stream.poll_next(cx) {
            this.timer.set(None);
            return Poll::Ready(next.map(Ok));
        }
        if this.timer.is_none() {
            let deadline = this.clock.now().saturating_add(*this.limit);
            this.timer.set(Some(this.clock.sleep_until(deadline)));
        }
        ready!(this.timer.as_mut().as_pin_mut().unwrap().poll(cx));
        if spent {
            this.timer.set(Some(this.clock.sleep_until(Duration::ZERO)));
            *this.over = true;
            return crate::coop::defer(cx);
        }
        this.timer.set(None);
        Poll::Ready(Some(Err(Elapsed)))
    }
}

/// A stream over an iterator. See [iter].
pub struct Iter<I>(I);
impl<I> Unpin for Iter<I> {}

/// Yield the elements of an iterator. Each spends one unit of the
/// cooperative budget, since the iterator never waits.
pub fn iter<I: IntoIterator>(items: I) -> Iter<I::IntoIter> {
    Iter(items.into_iter())
}
impl<I: Iterator> Stream for Iter<I> {
    type Item = I::Item;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<I::Item>> {
        ready!(poll_checkpoint(cx));
        Poll::Ready(self.0.next())
    }
}

/// A stream over a poll function. See [poll_fn].
pub struct PollFn<F>(F);
impl<F> Unpin for PollFn<F> {}

/// Build a stream from a poll function. This also adapts foreign streams.
/// A pinned `futures_core::Stream` named `s` becomes
/// `poll_fn(move |cx| s.as_mut().poll_next(cx))`.
pub fn poll_fn<T, F: FnMut(&mut Context<'_>) -> Poll<Option<T>>>(f: F) -> PollFn<F> {
    PollFn(f)
}
impl<T, F: FnMut(&mut Context<'_>) -> Poll<Option<T>>> Stream for PollFn<F> {
    type Item = T;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        (self.0)(cx)
    }
}

pin_project! {
    /// A stream driven by a repeated async step. See [unfold].
    pub struct Unfold<S, F, Fut> {
        #[pin]
        step: Option<Fut>,
        state: Option<S>,
        f: F,
    }
}

/// Build a stream from a state and an async step. The step returns an
/// element with the next state, or None to end the stream.
///
/// An unfinished step stays in the stream when `next` is dropped. Its state
/// and registrations live until the stream is polled again or dropped. The
/// stream can be polled after its end.
pub fn unfold<S, T, F, Fut>(state: S, f: F) -> Unfold<S, F, Fut>
where
    F: FnMut(S) -> Fut,
    Fut: Future<Output = Option<(T, S)>>,
{
    Unfold {
        step: None,
        state: Some(state),
        f,
    }
}
impl<S, T, F, Fut> Stream for Unfold<S, F, Fut>
where
    F: FnMut(S) -> Fut,
    Fut: Future<Output = Option<(T, S)>>,
{
    type Item = T;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut this = self.project();
        if let Some(state) = this.state.take() {
            this.step.set(Some((this.f)(state)));
        }
        let Some(step) = this.step.as_mut().as_pin_mut() else {
            return Poll::Ready(None);
        };
        let next = ready!(step.poll(cx));
        this.step.set(None);
        Poll::Ready(next.map(|(item, state)| {
            *this.state = Some(state);
            item
        }))
    }
}

pin_project! {
    // A step that only waits in a queue. It can be dropped and started again
    // from a copy of its state without losing anything.
    struct Requeue<S, F, Fut> {
        #[pin]
        steps: Unfold<S, F, Fut>,
        state: S,
    }
}
impl<S: Clone, T, F, Fut> Stream for Requeue<S, F, Fut>
where
    F: FnMut(S) -> Fut,
    Fut: Future<Output = Option<(T, S)>>,
{
    type Item = T;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.project().steps.poll_next(cx)
    }
    fn release(self: Pin<&mut Self>) {
        let this = self.project();
        let mut steps = this.steps.project();
        if steps.step.is_some() {
            // Dropping a pending receive passes a wake it holds to a peer.
            steps.step.set(None);
            *steps.state = Some(this.state.clone());
        }
    }
}

/// Receive from an MPMC channel until it is closed and drained.
///
/// While pending, the stream waits in line with the other receivers. An
/// abandoned [next](Stream::next) leaves the line, so an idle stream does not
/// hold back its peers. Code that calls [poll_next](Stream::poll_next)
/// directly should call [release](Stream::release) or drop the stream before
/// it stops polling.
pub fn from_receiver<T>(rx: channel::Receiver<T>) -> impl Stream<Item = T> {
    let state = rx.clone();
    let steps = unfold(rx, |rx| async move {
        let item = rx.recv().await.ok()?;
        Some((item, rx))
    });
    Requeue { steps, state }
}

/// Receive from an SPSC or MPSC channel until it is closed and drained.
pub fn from_single_receiver<T>(rx: channel::SingleReceiver<T>) -> impl Stream<Item = T> {
    unfold(rx, |mut rx| async move {
        let item = rx.recv().await.ok()?;
        Some((item, rx))
    })
}

/// Receive priorities and values from a priority channel until it is closed
/// and drained.
pub fn from_priority<T>(rx: priority::Receiver<T>) -> impl Stream<Item = (u8, T)> {
    unfold(rx, |rx| async move {
        let item = rx.recv().await.ok()?;
        Some((item, rx))
    })
}

/// Receive from a rendezvous channel until it is closed.
///
/// An abandoned [next](Stream::next) leaves the line as in [from_receiver].
/// The value stays with its sender for another receiver.
pub fn from_rendezvous<T>(rx: rendezvous::Receiver<T>) -> impl Stream<Item = T> {
    let state = rx.clone();
    let steps = unfold(rx, |rx| async move {
        let item = rx.recv().await.ok()?;
        Some((item, rx))
    });
    Requeue { steps, state }
}

/// The number of messages a slow broadcast stream missed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lagged(pub u64);
impl std::fmt::Display for Lagged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "missed {} broadcast messages", self.0)
    }
}
impl std::error::Error for Lagged {}

/// Receive broadcasts until the channel is closed and drained. A lag is
/// reported once, then the stream resumes at the oldest retained message.
pub fn from_broadcast<T>(rx: broadcast::Receiver<T>) -> impl Stream<Item = Result<Arc<T>, Lagged>> {
    unfold(rx, |mut rx| async move {
        let item = match rx.recv().await {
            Ok(value) => Ok(value),
            Err(broadcast::RecvError::Lagged(missed)) => Err(Lagged(missed)),
            Err(broadcast::RecvError::Closed) => return None,
        };
        Some((item, rx))
    })
}

/// Yield each newest unseen snapshot until the sender is gone. Updates
/// between polls coalesce.
pub fn from_watch<T>(rx: watch::Receiver<T>) -> impl Stream<Item = Arc<T>> {
    unfold(rx, |mut rx| async move {
        let item = rx.changed().await.ok()?;
        Some((item, rx))
    })
}

/// Yield the scheduled instant of every tick. The stream ends only if the
/// schedule overflows.
pub fn from_interval(interval: crate::time::Interval) -> impl Stream<Item = Instant> {
    unfold(interval, |mut interval| async move {
        let tick = interval.tick().await?;
        Some((tick, interval))
    })
}

#[cfg_attr(not(feature = "internals"), allow(dead_code))]
pub(crate) mod simulated {
    use super::{unfold, Stream};

    /// Yield the scheduled tick of a virtual interval.
    pub fn from_sim_interval(interval: crate::sim::Interval) -> impl Stream<Item = u64> {
        unfold(interval, |mut interval| async move {
            let tick = interval.tick().await?;
            Some((tick, interval))
        })
    }
}
