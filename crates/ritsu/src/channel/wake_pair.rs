//! A successful send can release a waiting sender as well as a reader.
//! The callback catches user failures before returning to the dispatcher.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires forall|w: W| #[trigger] wake.requires((w,)),
    ensures
        match writer {
            Some(w) => out.0.is_some() && wake.ensures((w,), out.0.unwrap()),
            None => out.0.is_none(),
        },
        match reader {
            Some(w) => out.1.is_some() && wake.ensures((w,), out.1.unwrap()),
            None => out.1.is_none(),
        },
))]
pub(super) fn deliver<W, R, F: Fn(W) -> R>(
    writer: Option<W>,
    reader: Option<W>,
    wake: F,
) -> (Option<R>, Option<R>) {
    let mut sent = None;
    let mut received = None;
    if let Some(w) = writer {
        sent = Some(wake(w));
    }
    if let Some(w) = reader {
        received = Some(wake(w));
    }
    (sent, received)
}
