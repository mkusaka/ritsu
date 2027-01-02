#[cfg(verus_only)]
use super::{cut, delivery::Log, std_specs::guarded};
use super::{sync::MutexGuard, Instant, Publication, Waiting, Waker};
#[cfg(verus_only)]
use vstd::prelude::*;

// Consume the guard here. Neither the count callback nor the wake loop
// receives it, even when the store contributed no entries.
#[inline]
#[cfg_attr(verus_only, verus_spec(
    with Tracked(log): Tracked<&mut Log>
    requires guarded(&waiting).valid(), old(p).valid(),
    ensures final(log).calls == old(log).calls,
        cut(guarded(&waiting).timers@, now, old(batch)@, final(batch)@), final(p).valid(),
))]
pub(super) fn detach<U>(
    mut waiting: MutexGuard<'_, Waiting<U, Waker>>,
    now: Instant,
    batch: &mut Vec<Waker>,
    p: &mut Publication<'_>,
) -> Option<U> {
    waiting.fire(now, batch, p)
}
