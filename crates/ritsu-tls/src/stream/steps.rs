use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// Histories of plaintext and error events handed to the read loop.
pub(super) uninterp spec fn history<S>(source: S) -> Seq<u8>;
pub(super) uninterp spec fn errors<S, E>(source: S) -> Seq<E>;
pub(super) uninterp spec fn clean<S>(source: S) -> bool;
// Per-call observations of the adapter, not persistent stream properties.
pub(super) uninterp spec fn current<S>(source: S) -> nat;
pub(super) uninterp spec fn suspension<S>(source: S) -> (bool, Option<nat>);
pub(super) uninterp spec fn confirmed<S>(source: S) -> bool;

pub(super) open spec fn event<S, E>(before:S, after:S, result: Option<Result<usize,E>>, dst:Seq<u8>) -> bool {
    current(before) == current(after) && match result {
        Some(Ok(n)) => n <= dst.len() && (n == 0 ==> confirmed(after))
            && history(after) == history(before) + dst.take(n as int)
            && (n == 0 ==> clean(after)) && errors::<S,E>(after) == errors::<S,E>(before),
        Some(Err(e)) => history(after) == history(before) && errors::<S,E>(after) == errors::<S,E>(before).push(e),
        None => !confirmed(after) && history(after) == history(before) && errors::<S,E>(after) == errors::<S,E>(before),
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Source<E>: Sized {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        event::<Self,E>(*old(self), *final(self), None, Seq::empty()),
        !out ==> suspension(*final(self)) == (true, Some(current(*old(self)))),
    ))]
    fn checkpoint_and_push(&mut self) -> bool;

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(dst).len() > 0,
        ensures final(dst).len() == old(dst).len(), event(*old(self), *final(self), out, final(dst)@),
    ))]
    fn take(&mut self, dst: &mut [u8]) -> Option<Result<usize, E>>;

    #[cfg_attr(verus_only, verus_spec(out => ensures
        event::<Self,E>(*old(self), *final(self), match out { Some(e) => Some(Err(e)), None => None }, Seq::empty()),
    ))]
    fn deferred(&mut self) -> Option<E>;

    #[cfg_attr(verus_only, verus_spec(out => ensures
        event::<Self,E>(*old(self), *final(self), match out { Poll::Ready(Err(e)) => Some(Err(e)), _ => None }, Seq::empty()),
        out is Pending ==> suspension(*final(self)).1 == Some(current(*old(self))),
    ))]
    fn process(&mut self) -> Poll<Result<(), E>>;
}

/// Ciphertext progress is not plaintext progress. A peer need not send data.
#[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(dst).len() > 0,
    ensures final(dst).len() == old(dst).len(),
        event(*old(source), *final(source), match out { Poll::Ready(r) => Some(r), Poll::Pending => None }, final(dst)@),
        out is Pending ==> suspension(*final(source)).1 == Some(current(*old(source))),
))]
fn more<E, S: Source<E>>(source: &mut S, dst: &mut [u8]) -> Poll<Result<usize, E>> {
    #[cfg_attr(verus_only, verus_spec(invariant
        dst.len() > 0, dst.len() == old(dst).len(), history(*source) == history(*old(source)),
        errors::<S,E>(*source) == errors::<S,E>(*old(source)), current(*source) == current(*old(source)),
    ))]
    loop {
        if !source.checkpoint_and_push() {
            return Poll::Pending;
        }
        let next = source.take(dst);
        if let Some(result) = next {
            return Poll::Ready(result);
        }
        if let Some(error) = source.deferred() {
            return Poll::Ready(Err(error));
        }
        match source.process() {
            Poll::Ready(Ok(())) => (),
            Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
            Poll::Pending => return Poll::Pending,
        }
    }
}

/// Only an error after a prefix needs saving. EOF will be seen again.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures final(dst).len() == old(dst).len(),
        out.0 is Pending ==> suspension(*final(source)).1 == Some(current(*old(source))),
        match out.0 {
            Poll::Ready(Ok(n)) => n <= old(dst).len()
                && history(*final(source)) == history(*old(source)) + final(dst)@.take(n as int)
                && (n == 0 && old(dst).len() > 0 ==> clean(*final(source)) && confirmed(*final(source)))
                && match out.1 {
                    Some(e) => n > 0 && errors::<S,E>(*final(source)) == errors::<S,E>(*old(source)).push(e),
                    None => errors::<S,E>(*final(source)) == errors::<S,E>(*old(source)),
                },
            Poll::Ready(Err(e)) => out.1.is_none() && event::<S,E>(*old(source), *final(source), Some(Err(e)), final(dst)@),
            Poll::Pending => out.1.is_none() && event::<S,E>(*old(source), *final(source), None, final(dst)@),
        },
))]
pub(super) fn read<E, S: Source<E>>(
    source: &mut S,
    dst: &mut [u8],
) -> (Poll<Result<usize, E>>, Option<E>) {
    let mut count = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant count <= dst.len(), dst.len() == old(dst).len(),
            history(*source) == history(*old(source)) + dst@.take(count as int),
            errors::<S,E>(*source) == errors::<S,E>(*old(source)), current(*source) == current(*old(source)),
        decreases dst.len() - count,
    ))]
    while count < dst.len() {
        let next = more(source, &mut dst[count..]);
        match next {
            Poll::Ready(Ok(0)) => return (Poll::Ready(Ok(count)), None),
            Poll::Ready(Ok(n)) => count += n,
            Poll::Ready(Err(e)) => {
                if count == 0 {
                    return (Poll::Ready(Err(e)), None);
                }
                return (Poll::Ready(Ok(count)), Some(e));
            }
            Poll::Pending => {
                if count == 0 {
                    return (Poll::Pending, None);
                }
                return (Poll::Ready(Ok(count)), None);
            }
        }
    }
    (Poll::Ready(Ok(count)), None)
}

#[cfg(verus_only)]
verus! {
// Input to rustls: Some(byte) for accepted data, None for a close request.
pub(super) uninterp spec fn requests<C>(conn: C) -> Seq<Option<u8>>;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Notify: Sized {
    #[cfg_attr(verus_only, verus_spec(ensures requests(*final(self)) == requests(*old(self)).push(None)))]
    fn notify(&mut self);
}

#[cfg_attr(verus_only, verus_spec(ensures
    *final(closed),
    requests(*final(conn)) == if *old(closed) { requests(*old(conn)) } else { requests(*old(conn)).push(None) },
))]
pub(super) fn begin_close<C: Notify>(closed: &mut bool, conn: &mut C) {
    if !*closed {
        *closed = true;
        conn.notify();
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.0 == !handshaking,
    out.1 == (!handshaking && tickets && !failed),
))]
pub(super) fn handshake_exit(handshaking: bool, tickets: bool, failed: bool) -> (bool, bool) {
    let finished = !handshaking;
    (finished, finished && tickets && !failed)
}

/// Only the handshake can issue the application writer's capability.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Complete<S>(S);

#[cfg_attr(verus_only, verus_verify)]
impl<S> Complete<S> {
    #[cfg_attr(verus_only, verus_spec(r => ensures *r == owner(*self)))]
    pub(super) fn shared(&self) -> &S {
        &self.0
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == owner(self)))]
    pub(super) fn into_shared(self) -> S {
        self.0
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct AfterFlush<S>(bool, S);

#[cfg_attr(verus_only, verus_verify)]
impl<S> AfterFlush<S> {
    #[cfg_attr(verus_only, verus_spec(r => ensures *r == flushing(*self)))]
    pub(super) fn shared(&self) -> &S {
        &self.1
    }
}

#[cfg(verus_only)]
verus! {
pub(super) closed spec fn finished<S>(next: AfterFlush<S>) -> bool { next.0 }
pub(super) closed spec fn flushing<S>(next: AfterFlush<S>) -> S { next.1 }
pub(super) closed spec fn owner<S>(done: Complete<S>) -> S { done.0 }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Flight<S> {
    Tickets(Complete<S>),
    Flush(AfterFlush<S>),
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Resume<S> {
    Done(Complete<S>),
    Read(S),
}

#[cfg_attr(verus_only, verus_spec(out => requires call_requires(observe, (&shared,)), ensures
    exists|v: (bool, bool, bool)| #[trigger] call_ensures(observe, (&shared,), v) && {
        &&& (out is Tickets) == (!v.0 && v.1 && !v.2)
        &&& match out {
            Flight::Flush(next) => flushing(next) == shared && finished(next) == (!v.0 && !v.2),
            Flight::Tickets(done) => owner(done) == shared,
        }
    },
))]
pub(super) fn flight<S, F: FnOnce(&S) -> (bool, bool, bool)>(shared: S, observe: F) -> Flight<S> {
    let (handshaking, tickets, failed) = observe(&shared);
    let (finished, shortcut) = handshake_exit(handshaking, tickets, failed);
    if shortcut {
        Flight::Tickets(Complete(shared))
    } else {
        Flight::Flush(AfterFlush(finished && !failed, shared))
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    match out {
        Err(error) => sent == Err(error),
        Ok(Resume::Done(done)) => sent.is_ok() && finished(next) && owner(done) == flushing(next),
        Ok(Resume::Read(shared)) => sent.is_ok() && !finished(next) && shared == flushing(next),
    },
))]
pub(super) fn resume<S, E>(next: AfterFlush<S>, sent: Result<(), E>) -> Result<Resume<S>, E> {
    match sent {
        Err(error) => Err(error),
        Ok(()) if next.0 => Ok(Resume::Done(Complete(next.1))),
        Ok(()) => Ok(Resume::Read(next.1)),
    }
}
