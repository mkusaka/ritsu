//! One transition with the alarm lock held. A past alarm may already have rung.
#[cfg(verus_only)]
use super::ClockOps;
use super::{Duration, Instant, DAY};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(
    requires forall|at: Instant, left: Duration| #[trigger] set.requires((at, left)),
    ensures
        final(current).is_some(), final(current).unwrap() <= due,
        old(current).is_some() && now < old(current).unwrap() <= due ==>
            *final(current) == *old(current),
        !(old(current).is_some() && now < old(current).unwrap() <= due) ==>
            final(current).unwrap() == if due > now + DAY { now + DAY } else { due as int },
        !(old(current).is_some() && now < old(current).unwrap() <= due) ==>
            exists|left: Duration| #[trigger] set.ensures((final(current).unwrap(), left), ())
                && 1 <= left <= DAY && left == if now < due {
                    final(current).unwrap() - now
                } else { 1int },
))]
pub(super) fn update(
    current: &mut Option<Instant>,
    due: Instant,
    now: Instant,
    set: impl FnOnce(Instant, Duration),
) {
    if matches!(*current, Some(at) if now < at && at <= due) {
        return;
    }
    // Zero would switch a timerfd off. Cache its actual horizon for the next wait.
    let left = due.saturating_duration_since(now);
    let at = if left > DAY { now + DAY } else { due };
    set(at, left.clamp(Duration::from_nanos(1), DAY));
    *current = Some(at);
}
