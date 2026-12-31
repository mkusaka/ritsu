//! Absolute limits are retained by the connection, not by the driving future.
use super::{Duration, Instant, Outcome, Poll};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(crate) open spec fn after(t: Instant, d: Option<Duration>) -> Option<Instant> {
    if d.is_some() && t + d.unwrap() <= u128::MAX { Some((t+d.unwrap()) as u128) } else { None }
}
pub(crate) open spec fn min_time(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    if b.is_some() && (a.is_none() || b.unwrap() < a.unwrap()) { b } else { a }
}
pub(crate) open spec fn due(at: Option<Instant>, now: Instant) -> bool {
    at.is_some() && at.unwrap() <= now
}
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == min_time(a,b)))]
pub(crate) fn earlier(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(_), None) => a,
        _ => b,
    }
}

/// An earlier output retry is not expiry of the receive timer, even on a late poll.
#[cfg_attr(verus_only, verus_spec(r => requires call_requires(now, ()), ensures
    wake.is_none() || end != wake ==> !r,
    wake.is_some() ==> exists|t: Instant| #[trigger] call_ensures(now, (), t) && r == (due(wake, t) && end == wake),
))]
pub(crate) fn receive_expired<F: FnOnce() -> Instant>(
    wake: Option<Instant>,
    end: Option<Instant>,
    now: F,
) -> bool {
    match wake {
        Some(at) => at <= now() && end == wake,
        None => false,
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == after(start,span)))]
fn deadline(start: Instant, span: Option<Duration>) -> Option<Instant> {
    start.checked_add(span?)
}

/// What one poll says about the peer. Only `Quiet` is evidence that it does nothing.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Look<T> {
    Done(T),
    Quiet,
    /// The poll woke its own task: it was interrupted, or yielded, before it could tell.
    Unknown,
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == match poll {
    Poll::Ready(v) => Look::Done(v),
    Poll::Pending => if woken { Look::Unknown } else { Look::Quiet },
}))]
pub(crate) fn look<T>(poll: Poll<T>, woken: bool) -> Look<T> {
    match poll {
        Poll::Ready(output) => Look::Done(output),
        Poll::Pending if woken => Look::Unknown,
        Poll::Pending => Look::Quiet,
    }
}

/// Judge an attempt after its limit. `None` ends the wait, so an unknown answer
/// gives it only once `left` more turns are used up.
#[cfg_attr(verus_only, verus_spec(r => ensures
    match look {
        Look::Done(v) => r == Poll::Ready(Some(v)) && *final(left) == *old(left),
        Look::Quiet => r == Poll::<Option<T>>::Ready(None) && *final(left) == *old(left),
        Look::Unknown if *old(left) > 0 => r == Poll::<Option<T>>::Pending && *final(left) == *old(left) - 1,
        Look::Unknown => r == Poll::<Option<T>>::Ready(None) && *final(left) == 0,
    },
))]
pub(crate) fn settle<T>(look: Look<T>, left: &mut u32) -> Poll<Option<T>> {
    match look {
        Look::Done(output) => Poll::Ready(Some(output)),
        Look::Unknown if *left > 0 => {
            *left -= 1;
            Poll::Pending
        }
        Look::Unknown | Look::Quiet => Poll::Ready(None),
    }
}

/// The close handshake and the client's subsequent EOF wait can both be resumed.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Closing {
    close: Option<Instant>,
    eof: Option<Instant>,
}

#[cfg(verus_only)]
verus! {
impl Closing {
    pub(crate) closed spec fn handshake(&self) -> Option<Instant> { self.close }
    pub(crate) closed spec fn stream_end(&self) -> Option<Instant> { self.eof }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Closing {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.handshake().is_none(), r.stream_end().is_none()))]
    pub(crate) fn new() -> Self {
        Self {
            close: None,
            eof: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.handshake()))]
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.close
    }

    #[cfg_attr(verus_only, verus_spec(requires call_requires(now, ()), ensures
        final(self).stream_end() == old(self).stream_end(),
        old(self).handshake().is_some() ==> final(self).handshake() == old(self).handshake(),
        old(self).handshake().is_none() ==> exists|t: Instant| #[trigger] call_ensures(now, (), t)
            && final(self).handshake() == after(t, Some(span)),
    ))]
    pub(crate) fn start<F: FnOnce() -> Instant>(&mut self, span: Duration, now: F) {
        arm(&mut self.close, span, now);
    }

    #[cfg_attr(verus_only, verus_spec(r => requires call_requires(now, ()), ensures
        final(self).handshake() == old(self).handshake(), r == final(self).stream_end(),
        !wait || old(self).stream_end().is_some() ==> r == old(self).stream_end(),
        wait && old(self).stream_end().is_none() ==> exists|t: Instant| #[trigger] call_ensures(now, (), t)
            && r == after(t, Some(span)),
    ))]
    pub(crate) fn server<F: FnOnce() -> Instant>(
        &mut self,
        wait: bool,
        span: Duration,
        now: F,
    ) -> Option<Instant> {
        if wait {
            arm(&mut self.eof, span, now);
        }
        self.eof
    }
}

// Take the clock sample lazily: resuming a wait needs no new sample.
#[cfg_attr(verus_only, verus_spec(r => requires call_requires(now,()), ensures
    r == *final(slot), old(slot).is_some() ==> r == *old(slot),
    old(slot).is_none() ==> exists|t:Instant| #[trigger] call_ensures(now,(),t) && r == after(t,Some(span)),
))]
pub(crate) fn arm<F: FnOnce() -> Instant>(
    slot: &mut Option<Instant>,
    span: Duration,
    now: F,
) -> Option<Instant> {
    if slot.is_none() {
        *slot = now().checked_add(span);
    }
    *slot
}

#[cfg_attr(verus_only, verus_spec(r => requires call_requires(now,()), ensures
    r == (!completed && !*old(late)),
    completed ==> final(slot).is_none() && !*final(late),
    !completed ==> *final(late),
    !completed && *old(late) ==> *final(slot) == *old(slot),
    r ==> exists|t:Instant| #[trigger] call_ensures(now,(),t) && *final(slot) == after(t,Some(chance)),
))]
pub(crate) fn retry_write<F: FnOnce() -> Instant>(
    slot: &mut Option<Instant>,
    late: &mut bool,
    completed: bool,
    chance: Duration,
    now: F,
) -> bool {
    if completed {
        *slot = None;
        *late = false;
        return false;
    }
    if *late {
        return false;
    }
    *late = true;
    *slot = now().checked_add(chance);
    true
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == if unfinished && limit.is_some() {
    after(now,Some(if waited >= limit.unwrap() { 0 } else { (limit.unwrap()-waited) as u128 }))
} else { None }))]
pub(crate) fn message(
    now: Instant,
    unfinished: bool,
    limit: Option<Duration>,
    waited: Duration,
) -> Option<Instant> {
    if !unfinished {
        return None;
    }
    now.checked_add(limit?.saturating_sub(waited))
}

/// A blocked send reads at most once per slice. Closing has its own deadline.
#[cfg_attr(verus_only, verus_spec(r => ensures r == (!closing && unfinished &&
    limit.is_some() && waited >= limit.unwrap())))]
pub(crate) fn ahead_expired(
    closing: bool,
    unfinished: bool,
    limit: Option<Duration>,
    waited: Duration,
) -> bool {
    !closing && unfinished && matches!(limit, Some(l) if l <= waited)
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == (expired && *old(probed)), *final(probed) == r))]
pub(crate) fn exhausted(probed: &mut bool, expired: bool) -> bool {
    if !expired {
        *probed = false;
    }
    *probed
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == if total + elapsed > u128::MAX { u128::MAX } else { (total + elapsed) as u128 }))]
pub(crate) fn charge(total: Duration, elapsed: Duration) -> Duration {
    total.saturating_add(elapsed)
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct KeepAlive {
    pub(crate) received: Instant,
    pub(crate) interval: Option<Duration>,
    pub(crate) idle: Option<Duration>,
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Wait {
    pub(crate) wake: Option<Instant>,
    pub(crate) expired: bool,
    pub(crate) expiry: Outcome,
}

#[cfg(verus_only)]
verus! {
impl KeepAlive {
    pub(crate) open spec fn alarm(&self, last: Option<Instant>) -> Option<Instant> {
        after(if last.is_some() && last.unwrap() > self.received { last.unwrap() } else { self.received }, self.interval)
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl KeepAlive {
    /// A closing connection uses only its own deadline, even if unrepresentable.
    #[cfg_attr(verus_only, verus_spec(r => ensures ({
        let idle = after(self.received,self.idle);
        let alarm = self.alarm(*old(last));
        let send = close.is_none() && due(alarm,now);
        let limit = if close.is_some() { close.unwrap() } else { min_time(idle,rest) };
        &&& *final(ping) == (*old(ping) || send)
        &&& *final(last) == if send { Some(now) } else { *old(last) }
        &&& r.expired == due(limit,now)
        &&& r.wake == if close.is_some() { limit } else {
            min_time(limit,if send { after(now,self.interval) } else { alarm })
        }
        &&& r.expiry == if close.is_some() { Outcome::CloseTimeout }
            else if limit != idle { Outcome::MessageTimeout } else { Outcome::IdleTimeout }
    })))]
    pub(crate) fn plan(
        &self,
        now: Instant,
        rest: Option<Instant>,
        close: Option<Option<Instant>>,
        last: &mut Option<Instant>,
        ping: &mut bool,
    ) -> Wait {
        if let Some(limit) = close {
            return Wait {
                wake: limit,
                expired: matches!(limit, Some(t) if t <= now),
                expiry: Outcome::CloseTimeout,
            };
        }
        let quiet = match *last {
            Some(t) => t.max(self.received),
            None => self.received,
        };
        let mut alarm = deadline(quiet, self.interval);
        if matches!(alarm, Some(t) if t <= now) {
            *ping = true;
            *last = Some(now);
            alarm = deadline(now, self.interval);
        }
        let idle = deadline(self.received, self.idle);
        let limit = earlier(idle, rest);
        Wait {
            wake: earlier(limit, alarm),
            expired: matches!(limit, Some(t) if t <= now),
            expiry: if limit == idle {
                Outcome::IdleTimeout
            } else {
                Outcome::MessageTimeout
            },
        }
    }
}
