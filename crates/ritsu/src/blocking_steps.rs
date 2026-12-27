//! Select a reply path after the worker catches an unwind.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out =>
    requires match result {
        Ok(value) => publish.requires((sender, value)),
        Err(error) => abandon.requires((sender, error)),
    },
    ensures match result {
        Ok(value) => publish.ensures((sender, value), out),
        Err(error) => abandon.ensures((sender, error), out),
    },
))]
pub(super) fn finish_job<S, T, E, R, P, A>(
    sender: S,
    result: Result<T, E>,
    publish: P,
    abandon: A,
) -> R
where
    P: FnOnce(S, T) -> R,
    A: FnOnce(S, E) -> R,
{
    match result {
        Ok(value) => publish(sender, value),
        Err(error) => abandon(sender, error),
    }
}
