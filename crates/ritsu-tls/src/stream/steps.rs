#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// History is the plaintext removed from the session, not ciphertext read ahead.
pub(super) uninterp spec fn history<S>(source: S) -> Seq<u8>;
pub(super) uninterp spec fn clean<S>(source: S) -> bool;
}

/// The boundary of one call to poll_more. Its implementation also runs
/// checkpoints and drives the record sender, which may wake the other half.
#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Source<E>: Sized {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(dst).len() > 0,
        ensures final(dst).len() == old(dst).len(),
            match out {
                Some(Ok(n)) => n <= old(dst).len()
                    && history(*final(self)) == history(*old(self)) + final(dst)@.take(n as int)
                    && (n == 0 ==> clean(*final(self))),
                _ => history(*final(self)) == history(*old(self)),
            },
    ))]
    fn next(&mut self, dst: &mut [u8]) -> Option<Result<usize, E>>;
}

#[cfg_attr(verus_only, verus_verify)]
enum ReadStep<E> {
    More(usize),
    Return(Result<usize, E>),
    Wait,
}

/// None means pending. Only an error following a prefix needs saving:
/// the next call will see EOF again without our help.
#[cfg_attr(verus_only, verus_spec(out =>
    requires match next { Some(Ok(n)) => count + n <= usize::MAX, _ => true },
    ensures
        match next {
            None => out.0 == (if count == 0 { ReadStep::Wait } else { ReadStep::Return(Ok(count)) }) && out.1 == None,
            Some(Err(e)) => if count == 0 {
                out.0 == ReadStep::Return(Err(e)) && out.1 == None
            } else { out.0 == ReadStep::Return(Ok(count)) && out.1 == Some(e) },
            Some(Ok(n)) => out.1 == None && (if n == 0 {
                out.0 == ReadStep::Return(Ok(count))
            } else { out.0 == ReadStep::More((count + n) as usize) }),
        },
        (out.0 == ReadStep::Return(Ok(0))) == (count == 0 && next == Some(Ok(0))),
))]
fn read_step<E>(count: usize, next: Option<Result<usize, E>>) -> (ReadStep<E>, Option<E>) {
    match next {
        Some(Ok(0)) => (ReadStep::Return(Ok(count)), None),
        Some(Ok(n)) => (ReadStep::More(count + n), None),
        Some(Err(e)) if count > 0 => (ReadStep::Return(Ok(count)), Some(e)),
        Some(Err(e)) => (ReadStep::Return(Err(e)), None),
        None if count > 0 => (ReadStep::Return(Ok(count)), None),
        None => (ReadStep::Wait, None),
    }
}

/// Poll until the destination is full or a source event stops this read.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures final(dst).len() == old(dst).len(),
        match out.0 {
            Some(Ok(n)) => n <= old(dst).len()
                && history(*final(source)) == history(*old(source)) + final(dst)@.take(n as int)
                && (n == 0 && old(dst).len() > 0 ==> clean(*final(source)))
                && (out.1.is_some() ==> n > 0),
            _ => history(*final(source)) == history(*old(source)) && out.1.is_none(),
        },
))]
pub(super) fn read<E, S: Source<E>>(
    source: &mut S,
    dst: &mut [u8],
) -> (Option<Result<usize, E>>, Option<E>) {
    let mut count = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant count <= dst.len(), dst.len() == old(dst).len(),
            history(*source) == history(*old(source)) + dst@.take(count as int),
        decreases dst.len() - count,
    ))]
    while count < dst.len() {
        let next = source.next(&mut dst[count..]);
        let (step, deferred) = read_step(count, next);
        match step {
            ReadStep::More(total) => count = total,
            ReadStep::Return(result) => return (Some(result), deferred),
            ReadStep::Wait => return (None, deferred),
        }
    }
    (Some(Ok(count)), None)
}

#[cfg_attr(verus_only, verus_spec(out => ensures *final(closed), out == !*old(closed)))]
pub(super) fn begin_close(closed: &mut bool) -> bool {
    if *closed {
        return false;
    }
    *closed = true;
    true
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.0 == !handshaking,
    out.1 == (!handshaking && tickets && !failed),
))]
pub(super) fn handshake_exit(handshaking: bool, tickets: bool, failed: bool) -> (bool, bool) {
    let finished = !handshaking;
    (finished, finished && tickets && !failed)
}
