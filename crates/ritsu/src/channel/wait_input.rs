//! Taking the listener and input in distinct steps lets the caller
//! isolate their destructors even if the first unwinds.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures
    if observer {
        out == (*old(listener), None)
            && final(listener).is_none() && *final(input) == *old(input)
    } else {
        out == (None, *old(input))
            && *final(listener) == *old(listener) && final(input).is_none()
    },
))]
pub(super) fn visit<W, T>(
    listener: &mut Option<W>,
    input: &mut Option<T>,
    observer: bool,
) -> (Option<W>, Option<T>) {
    if observer {
        (listener.take(), None)
    } else {
        (None, input.take())
    }
}

// This guard is live across budget checks. The channel module supplies
// the Drop implementation, which sees an empty slot after take.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct SendInput<T>(pub(crate) Option<T>);

impl<T> SendInput<T> {
    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).0.is_some(),
        ensures Some(out)==old(self).0, final(self).0.is_none(),
    ))]
    pub(crate) fn take(&mut self) -> T {
        self.0.take().unwrap()
    }
}
