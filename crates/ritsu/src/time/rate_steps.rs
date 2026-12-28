//! The arithmetic of a bucket. The caller holds its lock throughout each refill and charge.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Whether a call may try at once, because nobody waits.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (waiting == 0)))]
pub(super) fn uncontended(waiting: usize) -> bool {
    waiting == 0
}

/// The latest time that any call has read.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (if later { now } else { seen })))]
pub(super) fn observed<T>(seen: T, now: T, later: bool) -> T {
    if later {
        now
    } else {
        seen
    }
}

/// The tokens after some periods, and whether the bucket is full.
#[cfg_attr(verus_only, verus_spec(out =>
    requires tokens <= capacity,
    ensures tokens <= out.0 <= capacity,
        out.1 == (tokens + periods >= capacity),
        out.1 ==> out.0 == capacity,
        !out.1 ==> out.0 == tokens + periods && periods < u32::MAX,
))]
pub(super) fn refill(tokens: u32, capacity: u32, periods: u128) -> (u32, bool) {
    if periods >= (capacity - tokens) as u128 {
        (capacity, true)
    } else {
        (tokens + periods as u32, false)
    }
}

/// The tokens that are left, or how many are missing.
#[cfg_attr(verus_only, verus_spec(out => ensures match out {
    Ok(left) => left + request == tokens,
    Err(need) => 0 < need && tokens + need == request,
}))]
pub(super) fn charge(tokens: u32, request: u32) -> Result<u32, u32> {
    if request <= tokens {
        Ok(tokens - request)
    } else {
        Err(request - tokens)
    }
}

/// The deadline if it was reached. None is one that cannot be represented.
#[cfg_attr(verus_only, verus_spec(out => ensures match out {
    Ok(end) => deadline == Some(end) && reached,
    Err(wait) => deadline == wait && (!reached || deadline.is_none()),
}))]
pub(super) fn matured<T>(deadline: Option<T>, reached: bool) -> Result<T, Option<T>> {
    match deadline {
        Some(due) if reached => Ok(due),
        other => Err(other),
    }
}
