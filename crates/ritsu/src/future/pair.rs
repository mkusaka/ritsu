//! Futures that hold others by value. An async function would store each
//! argument twice, once as such and once where it is awaited, and nesting
//! multiplies that. These store it once. Fields are dropped from top to bottom,
//! in the order in which an async function drops its variables.
use super::{fuse, Either, Fuse, Member};
use std::{
    future::{Future, IntoFuture},
    pin::Pin,
    task::{ready, Context, Poll},
};

pin_project_lite::pin_project! {
    /// See [race](super::race) and [either](super::either).
    pub(super) struct Race<L, R, F, G> {
        #[pin]
        right: Option<R>,
        #[pin]
        left: Option<L>,
        // Turn an output into that of the whole.
        of_left: F,
        of_right: G,
    }
}

impl<L, R, F, G> Race<L, R, F, G> {
    pub fn new(left: L, right: R, of_left: F, of_right: G) -> Self {
        Self {
            right: Some(right),
            left: Some(left),
            of_left,
            of_right,
        }
    }
}

const COMPLETED: &str = "polled after completion";

impl<L, R, F, G, T> Future for Race<L, R, F, G>
where
    L: Future,
    R: Future,
    F: Fn(L::Output) -> T,
    G: Fn(R::Output) -> T,
{
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut this = self.project();
        let left = this.left.as_mut().as_pin_mut().expect(COMPLETED);
        let output = match left.poll(cx) {
            Poll::Ready(output) => (this.of_left)(output),
            Poll::Pending => {
                let right = this.right.as_mut().as_pin_mut().expect(COMPLETED);
                (this.of_right)(ready!(right.poll(cx)))
            }
        };
        this.right.set(None);
        this.left.set(None);
        Poll::Ready(output)
    }
}

pin_project_lite::pin_project! {
    /// See [try_join](super::try_join).
    pub(super) struct Join<L, R, A, B> {
        // An abandoned output must not interrupt cleanup of its siblings.
        b: Member<B>,
        a: Member<A>,
        #[pin]
        right: Fuse<R>,
        #[pin]
        left: Fuse<L>,
        left_first: bool,
    }
}

impl<L, R, A, B, E> Join<L, R, A, B>
where
    L: Future<Output = Result<A, E>>,
    R: Future<Output = Result<B, E>>,
{
    pub fn new(left: L, right: R) -> Self {
        Self {
            b: Member(None),
            a: Member(None),
            right: fuse(right),
            left: fuse(left),
            left_first: true,
        }
    }
}

impl<L, R, A, B, E> Future for Join<L, R, A, B>
where
    L: Future<Output = Result<A, E>>,
    R: Future<Output = Result<B, E>>,
{
    type Output = Result<(A, B), E>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let first = *this.left_first;
        let mut failure = None;
        for left_turn in [first, !first] {
            if left_turn {
                match this.left.as_mut().poll(cx) {
                    Poll::Ready(Ok(output)) => this.a.0 = Some(output),
                    Poll::Ready(Err(error)) => failure = Some(error),
                    Poll::Pending => (),
                }
            } else {
                match this.right.as_mut().poll(cx) {
                    Poll::Ready(Ok(output)) => this.b.0 = Some(output),
                    Poll::Ready(Err(error)) => failure = Some(error),
                    Poll::Pending => (),
                }
            }
            if let Some(error) = failure {
                *this.b = Member(None);
                *this.a = Member(None);
                this.right.set(Fuse::terminated());
                this.left.set(Fuse::terminated());
                return Poll::Ready(Err(error));
            }
        }
        *this.left_first = !first;
        match (&mut this.a.0, &mut this.b.0) {
            (a @ Some(_), b @ Some(_)) => {
                Poll::Ready(Ok((a.take().expect("checked"), b.take().expect("checked"))))
            }
            _ => Poll::Pending,
        }
    }
}

pin_project_lite::pin_project! {
    pub(crate) struct Map<F, M> {
        #[pin]
        future: Option<F>,
        map: Option<M>,
    }
}

/// Change the output of a future. It is dropped before the function runs.
pub(crate) fn map<F: Future, M: FnOnce(F::Output) -> T, T>(future: F, map: M) -> Map<F, M> {
    Map {
        future: Some(future),
        map: Some(map),
    }
}

impl<F: Future, M: FnOnce(F::Output) -> T, T> Future for Map<F, M> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut this = self.project();
        let future = this.future.as_mut().as_pin_mut().expect(COMPLETED);
        let output = ready!(future.poll(cx));
        this.future.set(None);
        let map = this.map.take().expect(COMPLETED);
        Poll::Ready(map(output))
    }
}

pin_project_lite::pin_project! {
    #[project = Stage]
    pub(crate) enum Then<F, N, G> {
        First { #[pin] future: F, next: Option<N> },
        Second { #[pin] future: G },
        Done,
    }
}

/// Run another future on the output of the first one, in the same place. The
/// first one is dropped once the function has made the second.
pub(crate) fn then<F, N, G>(future: F, next: N) -> Then<F, N, G>
where
    F: Future,
    N: FnOnce(F::Output) -> G,
    G: Future,
{
    Then::First {
        future,
        next: Some(next),
    }
}

impl<F: Future, N: FnOnce(F::Output) -> G, G: Future> Future for Then<F, N, G> {
    type Output = G::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<G::Output> {
        if let Stage::First { future, next } = self.as_mut().project() {
            let output = ready!(future.poll(cx));
            let next = next.take().expect(COMPLETED);
            self.set(Self::Second {
                future: next(output),
            });
        }
        let Stage::Second { future } = self.as_mut().project() else {
            panic!("{COMPLETED}");
        };
        let output = ready!(future.poll(cx));
        self.set(Self::Done);
        Poll::Ready(output)
    }
}

pin_project_lite::pin_project! {
    /// One branch of [select!](crate::select!).
    #[project = Step]
    pub(super) enum Branch<F: IntoFuture, M> {
        // Converted at the first poll, as by an await.
        New { future: Option<F>, matches: Option<M> },
        Running { #[pin] future: F::IntoFuture, matches: Option<M> },
        Done,
    }
}

impl<F: IntoFuture, M> Branch<F, M> {
    pub fn new(enabled: bool, future: F, matches: M) -> Self {
        Self::New {
            future: Some(future),
            // Without it the branch is disabled.
            matches: enabled.then_some(matches),
        }
    }
}

impl<F: IntoFuture, M: FnOnce(&F::Output) -> bool> Future for Branch<F, M> {
    type Output = Option<F::Output>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Step::New { future, matches } = self.as_mut().project() {
            let Some(matches) = matches.take() else {
                self.set(Self::Done);
                return Poll::Ready(None);
            };
            let future = future.take().expect(COMPLETED).into_future();
            self.set(Self::Running {
                future,
                matches: Some(matches),
            });
        }
        let Step::Running { future, matches } = self.as_mut().project() else {
            panic!("{COMPLETED}");
        };
        let output = ready!(future.poll(cx));
        let matches = matches.take().expect(COMPLETED);
        self.set(Self::Done);
        Poll::Ready(matches(&output).then_some(output))
    }
}

pin_project_lite::pin_project! {
    /// A branch of [select!](crate::select!) and the ones below it.
    pub(super) struct FirstMatch<A, B> {
        #[pin]
        rest: Fuse<B>,
        #[pin]
        branch: Fuse<A>,
        // Do not ask the fuses. A shared reference to a suspended future would
        // conflict with the references it holds into itself.
        branch_done: bool,
        rest_done: bool,
    }
}

impl<A: Future, B: Future> FirstMatch<A, B> {
    pub fn new(branch: A, rest: B) -> Self {
        Self {
            rest: fuse(rest),
            branch: fuse(branch),
            branch_done: false,
            rest_done: false,
        }
    }
}

impl<A, B, T, U> Future for FirstMatch<A, B>
where
    A: Future<Output = Option<T>>,
    B: Future<Output = Option<U>>,
{
    type Output = Option<Either<T, U>>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let mut found = None;
        if let Poll::Ready(output) = this.branch.as_mut().poll(cx) {
            *this.branch_done = true;
            found = output.map(Either::Left);
        }
        if found.is_none() {
            if let Poll::Ready(output) = this.rest.as_mut().poll(cx) {
                *this.rest_done = true;
                found = output.map(Either::Right);
            }
        }
        if found.is_none() && !(*this.branch_done && *this.rest_done) {
            return Poll::Pending;
        }
        this.rest.set(Fuse::terminated());
        this.branch.set(Fuse::terminated());
        Poll::Ready(found)
    }
}
