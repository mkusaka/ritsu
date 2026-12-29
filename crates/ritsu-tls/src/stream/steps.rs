#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum ReadStep<E> {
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
pub(super) fn read_step<E>(
    count: usize,
    next: Option<Result<usize, E>>,
) -> (ReadStep<E>, Option<E>) {
    match next {
        Some(Ok(0)) => (ReadStep::Return(Ok(count)), None),
        Some(Ok(n)) => (ReadStep::More(count + n), None),
        Some(Err(e)) if count > 0 => (ReadStep::Return(Ok(count)), Some(e)),
        Some(Err(e)) => (ReadStep::Return(Err(e)), None),
        None if count > 0 => (ReadStep::Return(Ok(count)), None),
        None => (ReadStep::Wait, None),
    }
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
