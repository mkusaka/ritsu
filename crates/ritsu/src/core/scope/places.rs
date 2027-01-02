//! The scope's alarm slot and the two places of a waiting spawn.
use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

/// A late first alarm must not displace its successor. Return the loser for drop after unlock.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures if again || old(place).is_none() {
        *final(place) == Some(alarm) && out == *old(place)
    } else {
        *final(place) == *old(place) && out == Some(alarm)
    },
    opens_invariants none
    no_unwind
))]
pub(super) fn install_alarm<A>(place: &mut Option<A>, alarm: A, again: bool) -> Option<A> {
    // Match directly: vstd's is_none contract has no invariant mask.
    if let (false, Some(_)) = (again, &*place) {
        return Some(alarm);
    }
    let mut other = Some(alarm);
    std::mem::swap(place, &mut other);
    other
}

/// Never offer a refused future to the runtime. A runtime refusal returns its input.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires refused.is_none() ==> start.requires((future,)),
        forall|r: Result<H, F>| #[trigger] start.ensures((future,), r) && r.is_err() ==> r == Err(future),
    ensures refused.is_some() ==> out == Err(future),
        refused.is_none() ==> start.ensures((future,), out),
        out.is_err() ==> out == Err(future),
))]
pub(super) fn attempt<F, H, E>(
    future: F,
    refused: Option<E>,
    start: impl FnOnce(F) -> Result<H, F>,
) -> Result<H, F> {
    match refused {
        None => start(future),
        Some(_) => Err(future),
    }
}

/// An available seat wins the race. Only a pending seat needs an end waiter.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires seat is Pending ==> end.requires(()),
    ensures match seat {
        Poll::Ready(_) => out == seat,
        Poll::Pending => match out {
            Poll::Ready(Err(e)) => end.ensures((), Poll::Ready(e)),
            Poll::Ready(Ok(_)) => false,
            Poll::Pending => end.ensures((), Poll::Pending),
        },
    },
))]
pub(super) fn select<E>(
    seat: Poll<Result<(), E>>,
    end: impl FnOnce() -> Poll<E>,
) -> Poll<Result<(), E>> {
    match seat {
        Poll::Pending => match end() {
            Poll::Ready(error) => Poll::Ready(Err(error)),
            Poll::Pending => Poll::Pending,
        },
        ready => ready,
    }
}

/// On error the guard still owes the scope a place. On success the permit owns both.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(held).is_some(), seat.is_ok() ==> owner.requires(()),
    ensures match seat {
        Err(e) => out == Err(e) && *final(held) == *old(held),
        Ok(r) => final(held).is_none() && match out {
            Ok(Some((s, got))) => owner.ensures((), s) && got == r,
            _ => false,
        },
    },
))]
pub(super) fn handoff<L, S, R, E>(
    held: &mut Option<L>,
    seat: Result<R, E>,
    owner: impl FnOnce() -> S,
) -> Result<Option<(S, R)>, E> {
    let seat = seat?;
    *held = None;
    Ok(Some((owner(), seat)))
}

/// Spawn and drop compete for the same pair. Never return just one place.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == *old(pair), final(pair).is_none(),
))]
pub(super) fn take<S, R>(pair: &mut Option<(S, R)>) -> Option<(S, R)> {
    pair.take()
}
