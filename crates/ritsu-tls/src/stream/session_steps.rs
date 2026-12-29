//! Session decisions while the connection is locked. The caller forwards
//! the failure bit only after releasing the session guard.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn input<C,F>(c: C, bytes: Seq<u8>) -> Result<usize,F>;
pub(super) uninterp spec fn packets<C,F>(c: C, bytes: Seq<u8>) -> Option<F>;
pub(super) uninterp spec fn pending<C,F>(c: C) -> Option<F>;
pub(super) uninterp spec fn converted<F,E>(f: F) -> E;
pub(super) uninterp spec fn shutdown<E>() -> E;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Packets<F>: Sized {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == input::<Self,F>(*old(self), bytes@), r.is_ok() ==> r->Ok_0 <= bytes.len(),
        r.is_ok() ==> pending::<Self,F>(*final(self)) == packets::<Self,F>(*old(self), bytes@)))]
    fn ingest(&mut self, bytes: &[u8]) -> Result<usize, F>;

    #[cfg_attr(verus_only, verus_spec(r => ensures r == pending::<Self,F>(*old(self))))]
    fn process(&mut self) -> Option<F>;
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.0 <= bytes.len(), r.1 == final(failure).is_some(), old(failure).is_some() ==> r.1,
    match input::<C,F>(*old(conn), bytes@) {
        Err(e) => r.0 == 0 && *final(failure) == Some(e),
        Ok(n) => r.0 == n && *final(failure) == match packets::<C,F>(*old(conn), bytes@) {
            Some(e) => Some(e), None => *old(failure),
        },
    }))]
pub(super) fn feed<C: Packets<F>, F>(
    conn: &mut C,
    failure: &mut Option<F>,
    bytes: &[u8],
) -> (usize, bool) {
    let count = match conn.ingest(bytes) {
        Ok(count) => count,
        Err(error) => {
            *failure = Some(error);
            return (0, true);
        }
    };
    if let Some(error) = conn.process() {
        *failure = Some(error);
    }
    (count, failure.is_some())
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Error<E>: Sized {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == converted::<Self,E>(*self)))]
    fn convert(&self) -> E;
    #[cfg_attr(verus_only, verus_spec(r => ensures r == shutdown::<E>()))]
    fn closed() -> E;
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r == if read.is_some() { read } else if failure.is_some() {
        Some(Err(converted::<F,E>(failure.unwrap())))
    } else { None }))]
pub(super) fn take<F: Error<E>, E>(
    read: Option<Result<usize, E>>,
    failure: &Option<F>,
) -> Option<Result<usize, E>> {
    match (read, failure) {
        (None, Some(error)) => Some(Err(error.convert())),
        (result, _) => result,
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r == if failure.is_some() { Err(converted::<F,E>(failure.unwrap())) }
        else if closed { Err(shutdown::<E>()) } else { Ok(()) }))]
pub(super) fn writable<F: Error<E>, E>(failure: &Option<F>, closed: bool) -> Result<(), E> {
    if let Some(error) = failure {
        return Err(error.convert());
    }
    if closed {
        return Err(F::closed());
    }
    Ok(())
}
