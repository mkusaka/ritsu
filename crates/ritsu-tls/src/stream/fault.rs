//! Keep the original send error for one caller, then its kind for both halves.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Fault<E, K> {
    Fresh(E),
    Reported(K),
}

#[cfg(verus_only)]
verus! {
pub(crate) uninterp spec fn kind<E, K>(error: E) -> K;
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) trait Error<K>: Sized {
    #[cfg_attr(verus_only, verus_spec(out => ensures out == kind::<Self, K>(*self)))]
    fn kind(&self) -> K;

    #[cfg_attr(verus_only, verus_spec(out => ensures kind::<Self, K>(out) == k))]
    fn from_kind(k: K) -> Self;
}

#[cfg_attr(verus_only, verus_spec(ensures *final(fault) == match result {
    Ok(()) => *old(fault),
    Err(error) => Some(Fault::Fresh(error)),
}))]
pub(crate) fn record<E, K>(fault: &mut Option<Fault<E, K>>, result: Result<(), E>) {
    if let Err(error) = result {
        *fault = Some(Fault::Fresh(error));
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_err() == old(fault).is_some(),
        final(fault).is_some() == old(fault).is_some(),
        match *old(fault) {
            None => out == Ok(()),
            Some(Fault::Fresh(e)) => out == Err(e) && *final(fault) == Some(Fault::Reported(kind::<E, K>(e))),
            Some(Fault::Reported(k)) => *final(fault) == *old(fault) && kind::<E, K>(out.unwrap_err()) == k,
        },
))]
pub(crate) fn check<E: Error<K>, K: Copy>(fault: &mut Option<Fault<E, K>>) -> Result<(), E> {
    match fault.take() {
        None => Ok(()),
        Some(Fault::Fresh(error)) => {
            *fault = Some(Fault::Reported(error.kind()));
            Err(error)
        }
        Some(Fault::Reported(k)) => {
            *fault = Some(Fault::Reported(k));
            Err(E::from_kind(k))
        }
    }
}
