use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// Histories of plaintext and error events handed to the read loop.
pub(super) uninterp spec fn history<S>(source: S) -> Seq<u8>;
pub(super) uninterp spec fn errors<S, E>(source: S) -> Seq<E>;
pub(super) uninterp spec fn clean<S>(source: S) -> bool;

pub(super) open spec fn event<S, E>(before:S, after:S, result: Option<Result<usize,E>>, dst:Seq<u8>) -> bool {
    match result {
        Some(Ok(n)) => n <= dst.len()
            && history(after) == history(before) + dst.take(n as int)
            && (n == 0 ==> clean(after)) && errors::<S,E>(after) == errors::<S,E>(before),
        Some(Err(e)) => history(after) == history(before) && errors::<S,E>(after) == errors::<S,E>(before).push(e),
        None => history(after) == history(before) && errors::<S,E>(after) == errors::<S,E>(before),
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Source<E>: Sized {
    #[cfg_attr(verus_only, verus_spec(out => ensures event::<Self,E>(*old(self), *final(self), None, Seq::empty())))]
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
    ))]
    fn process(&mut self) -> Poll<Result<(), E>>;
}

/// Ciphertext progress is not plaintext progress. A peer need not send data.
#[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(dst).len() > 0,
    ensures final(dst).len() == old(dst).len(),
        event(*old(source), *final(source), match out { Poll::Ready(r) => Some(r), Poll::Pending => None }, final(dst)@),
))]
fn more<E, S: Source<E>>(source: &mut S, dst: &mut [u8]) -> Poll<Result<usize, E>> {
    #[cfg_attr(verus_only, verus_spec(invariant
        dst.len() > 0, dst.len() == old(dst).len(), history(*source) == history(*old(source)),
        errors::<S,E>(*source) == errors::<S,E>(*old(source)),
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
        match out.0 {
            Poll::Ready(Ok(n)) => n <= old(dst).len()
                && history(*final(source)) == history(*old(source)) + final(dst)@.take(n as int)
                && (n == 0 && old(dst).len() > 0 ==> clean(*final(source)))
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
            errors::<S,E>(*source) == errors::<S,E>(*old(source)),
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
pub(super) struct Complete(());

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct AfterFlush(bool);

#[cfg(verus_only)]
verus! {
pub(super) closed spec fn finished(next: AfterFlush) -> bool { next.0 }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Flight {
    Tickets(Complete),
    Flush(AfterFlush),
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    (out is Tickets) == (!handshaking && tickets && !failed),
    match out { Flight::Flush(next) => finished(next) == (!handshaking && !failed), _ => true },
))]
pub(super) fn flight(handshaking: bool, tickets: bool, failed: bool) -> Flight {
    let (finished, shortcut) = handshake_exit(handshaking, tickets, failed);
    if shortcut {
        Flight::Tickets(Complete(()))
    } else {
        Flight::Flush(AfterFlush(finished && !failed))
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    match out {
        Err(error) => sent == Err(error),
        Ok(done) => sent.is_ok() && done.is_some() == finished(next),
    },
))]
pub(super) fn resume<E>(next: AfterFlush, sent: Result<(), E>) -> Result<Option<Complete>, E> {
    match sent {
        Err(error) => Err(error),
        Ok(()) if next.0 => Ok(Some(Complete(()))),
        Ok(()) => Ok(None),
    }
}
