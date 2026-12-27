// Admission releases the private response receiver only after the
// request has entered the mailbox. Rejection returns the original input.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures match outcome {
        Ok(()) => out == Ok::<R, M>(receipt),
        Err((message, _)) => out == Err::<R, M>(message),
    },
))]
pub(super) fn admitted<M, S, R>(outcome: Result<(), (M, Option<S>)>, receipt: R) -> Result<R, M> {
    match outcome {
        Ok(()) => Ok(receipt),
        Err((message, _)) => Err(message),
    }
}
