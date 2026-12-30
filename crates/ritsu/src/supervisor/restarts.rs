//! One child's run and restart budget. Group-induced stops are not charged.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Phase<T, S> {
    Waiting(T),
    Running { stop: S, since: T },
    // Cancellation is not completion.
    Stopping,
}

#[cfg_attr(verus_only, verus_verify)]
impl<T: Copy, S> Phase<T, S> {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires make.requires(()), forall|at: T| #[trigger] due.requires((at,)),
        ensures match (*old(self), out, *final(self)) {
            (Self::Waiting(at), Some(token), Self::Running { since, stop }) =>
                due.ensures((at,), true) && since == now && make.ensures((), (token, stop)),
            (Self::Waiting(at), None, _) => *final(self) == *old(self) && due.ensures((at,), false),
            (_, None, _) => *final(self) == *old(self),
            _ => false,
        },
    ))]
    pub(super) fn begin(
        &mut self,
        now: T,
        due: impl FnOnce(T) -> bool,
        make: impl FnOnce() -> (S, S),
    ) -> Option<S> {
        match *self {
            Self::Waiting(at) if due(at) => {}
            _ => return None,
        }
        let (token, stop) = make();
        *self = Self::Running { stop, since: now };
        Some(token)
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        ensures match *old(self) {
            Self::Running { stop, .. } => out == Some(stop) && *final(self) is Stopping,
            _ => out is None && *final(self) == *old(self),
        },
    ))]
    pub(super) fn stop(&mut self) -> Option<S> {
        if !matches!(self, Self::Running { .. }) {
            return None;
        }
        let mut previous = Self::Stopping;
        std::mem::swap(self, &mut previous);
        if let Self::Running { stop, .. } = previous {
            return Some(stop);
        }
        None
    }

    // Called only with the end of the outstanding run. A sibling restart has no delay.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires forall|t: T| #[trigger] next.requires((t,)),
        ensures match *old(self) {
            Self::Running { since, .. } => match out {
                Ok(Some(at)) => next.ensures((since,), Ok(at)) && *final(self) == Self::Waiting(at),
                Err(e) => next.ensures((since,), Err(e)) && *final(self) == *old(self),
                _ => false,
            },
            _ => match stopped {
                Some(e) => out == Err(e) && *final(self) == *old(self),
                None => out == Ok(None) && *final(self) == Self::Waiting(now),
            },
        },
    ))]
    pub(super) fn finish<E>(
        &mut self,
        now: T,
        stopped: Option<E>,
        next: impl FnOnce(T) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        match *self {
            Self::Running { since, .. } => {
                let at = next(since)?;
                *self = Self::Waiting(at);
                Ok(Some(at))
            }
            _ => {
                if let Some(reason) = stopped {
                    return Err(reason);
                }
                *self = Self::Waiting(now);
                Ok(None)
            }
        }
    }
}

#[inline]
#[allow(clippy::len_zero)] // vstd specifies VecDeque::len but not is_empty.
#[cfg_attr(verus_only, verus_spec(allowed =>
    requires forall|t: T| #[trigger] expired.requires((t,)),
    ensures final(recent)@.len() <= max || !allowed,
        exists|n: int| #![trigger old(recent)@.skip(n)] 0 <= n <= old(recent)@.len() && {
            let kept = old(recent)@.skip(n);
            &&& forall|i: int| 0 <= i < n ==> #[trigger] expired.ensures((old(recent)@[i],), true)
            &&& kept.len() > 0 ==> expired.ensures((kept[0],), false)
            &&& allowed == (kept.len() < max)
            &&& final(recent)@ == (if allowed { kept.push(now) } else { kept })
        },
))]
pub(super) fn charge<T: Copy>(
    recent: &mut VecDeque<T>,
    now: T,
    max: usize,
    expired: impl Fn(T) -> bool,
) -> bool {
    #[cfg(verus_only)]
    proof_decl! { let ghost mut removed: int = 0; }
    #[cfg_attr(verus_only, verus_spec(
        invariant 0 <= removed <= old(recent)@.len(), recent@ == old(recent)@.skip(removed),
            forall|i: int| 0 <= i < removed ==> #[trigger] expired.ensures((old(recent)@[i],), true),
            forall|t: T| #[trigger] expired.requires((t,)),
        ensures 0 <= removed <= old(recent)@.len(), recent@ == old(recent)@.skip(removed),
            forall|i: int| 0 <= i < removed ==> #[trigger] expired.ensures((old(recent)@[i],), true),
            recent@.len() > 0 ==> expired.ensures((recent@[0],), false),
        decreases recent@.len(),
    ))]
    while recent.len() != 0 {
        if !expired(recent[0]) {
            break;
        }
        recent.pop_front();
        #[cfg(verus_only)]
        proof! {
            removed = removed + 1;
            assert(recent@ =~= old(recent)@.skip(removed));
        }
    }
    if recent.len() >= max {
        return false;
    }
    recent.push_back(now);
    true
}
