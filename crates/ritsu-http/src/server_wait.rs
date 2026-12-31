//! Linear permits for the connection loop. Dropping one ends the history.
use super::{steps, Duration, ServerConfig};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Head(());
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Scanning(());
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Parsed(());
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Handler(());
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Returned(());
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Clean(());
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Drain(());

/// What a connection can wait for at its client. Every limit comes from [`limit`], so a
/// new wait does not compile without one, and the proof of the longest hold in
/// proofs/support/hold.rs does not compile without its share.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub(super) enum Wait {
    Idle,
    Head,
    /// The next piece, with the allowance for the bytes so far and the time spent.
    Body(Duration, Duration),
    /// Progress of a write or a flush. [`paced`] can shorten it.
    Write,
    Drain,
    Close,
    /// The end of the input, with the time since the last response.
    Linger(Option<Duration>),
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    match wait {
        Wait::Idle => out == config.idle_timeout,
        Wait::Head => out == config.header_timeout,
        Wait::Body(rate, waited) => out <= config.body_timeout
            && (out == 0 <==> config.body_timeout == 0 || waited >= rate || waited >= config.body_total_timeout)
            && (out > 0 ==> waited + out <= rate && waited + out <= config.body_total_timeout)
            && (out == config.body_timeout || waited + out >= rate || waited + out >= config.body_total_timeout),
        Wait::Write | Wait::Close => out == config.write_timeout,
        Wait::Drain => out == config.drain_timeout,
        Wait::Linger(Some(t)) if t < config.drain_timeout => out + t == config.drain_timeout,
        Wait::Linger(_) => out == 0,
    },
))]
pub(super) fn limit(wait: Wait, config: &ServerConfig) -> Duration {
    match wait {
        Wait::Idle => config.idle_timeout,
        Wait::Head => config.header_timeout,
        Wait::Body(rate, waited) => config
            .body_total_timeout
            .min(rate)
            .saturating_sub(waited)
            .min(config.body_timeout),
        Wait::Write => config.write_timeout,
        Wait::Drain => config.drain_timeout,
        Wait::Close => config.write_timeout,
        Wait::Linger(Some(elapsed)) => config.drain_timeout.saturating_sub(elapsed),
        Wait::Linger(None) => Duration::default(),
    }
}

#[cfg_attr(verus_only, verus_spec())]
pub(super) fn first() -> Head {
    Head(())
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == config.idle_timeout))]
pub(super) fn idle(_head: &Head, config: &ServerConfig) -> Duration {
    limit(Wait::Idle, config)
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Arrival {
    Scan,
    Close,
    Probe,
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    (out is Probe) == input.is_none(),
    (out is Scan) == (match input { Some(Ok(n)) => n > 0, _ => false }),
))]
pub(super) fn arrival<E>(input: Option<Result<usize, E>>) -> Arrival {
    match input {
        Some(Ok(1..)) => Arrival::Scan,
        Some(_) => Arrival::Close,
        None => Arrival::Probe,
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out.0 == config.header_timeout))]
pub(super) fn scan(_head: Head, config: &ServerConfig) -> (Duration, Scanning) {
    (limit(Wait::Head, config), Scanning(()))
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (head.is_none() && partial)))]
pub(super) fn refill<T>(head: &Option<T>, partial: bool) -> bool {
    head.is_none() && partial
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Scanned<T> {
    Idle(Head),
    Parsed(T, Parsed),
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    match result {
        Ok(Ok(Some(h))) => match out { Ok(Scanned::Parsed(v, _)) => v == h, _ => false },
        Ok(Ok(None)) => matches!(out, Ok(Scanned::Idle(_))),
        Ok(Err(e)) => out == Err(e),
        Err(_) => out == Err(expired),
    },
))]
pub(super) fn scanned<T, E, X>(
    _scan: Scanning,
    result: Result<Result<Option<T>, E>, X>,
    expired: E,
) -> Result<Scanned<T>, E> {
    match result {
        Ok(Ok(Some(head))) => Ok(Scanned::Parsed(head, Parsed(()))),
        Ok(Ok(None)) => Ok(Scanned::Idle(Head(()))),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(expired),
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.is_ok() == (!connect && !unknown),
    match out { Err(r) => r == if connect { steps::Route::Connect } else { steps::Route::Unsupported }, _ => true },
))]
pub(super) fn dispatch(
    _parsed: Parsed,
    connect: bool,
    unknown: bool,
) -> Result<Handler, steps::Route> {
    if connect {
        Err(steps::Route::Connect)
    } else if unknown {
        Err(steps::Route::Unsupported)
    } else {
        Ok(Handler(()))
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.is_some() == returned.is_some(),
    match out { Some((core, _)) => returned == Some(core), None => true },
))]
pub(super) fn settle<T>(_handler: Handler, returned: Option<T>) -> Option<(T, Returned)> {
    Some((returned?, Returned(())))
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    match out { Ok(_) => failure.is_none(), Err(e) => failure == Some(e) },
))]
pub(super) fn complete<E>(_returned: Returned, failure: Option<E>) -> Result<Clean, E> {
    match failure {
        None => Ok(Clean(())),
        Some(error) => Err(error),
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Ending {
    Refuse,
    Finish,
    Leave,
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    (out is Refuse) == (sending == steps::Sending::NotStarted),
    (out is Finish) == (sending != steps::Sending::NotStarted && clean.is_some()),
    *final(keep) == (*old(keep) && sending != steps::Sending::NotStarted),
))]
pub(super) fn ending(sending: steps::Sending, clean: &Option<Clean>, keep: &mut bool) -> Ending {
    if matches!(sending, steps::Sending::NotStarted) {
        *keep = false;
        Ending::Refuse
    } else if clean.is_some() {
        Ending::Finish
    } else {
        Ending::Leave
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum After {
    Stop,
    Close,
    Drain(Drain, u64),
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    (out is Stop) == (sending != steps::Sending::Complete || gone || broken || unflushed),
    (out is Drain) == (sending == steps::Sending::Complete && !gone && !broken && !unflushed
        && clean.is_some() && keep),
    match out { After::Drain(_, left) => left == budget, _ => true },
))]
pub(super) fn conclude(
    clean: Option<Clean>,
    sending: steps::Sending,
    gone: bool,
    broken: bool,
    unflushed: bool,
    keep: bool,
    budget: u64,
) -> After {
    match sending.conclude(gone, broken, unflushed, clean.is_some(), keep, budget) {
        steps::Next::Drain(left) => After::Drain(Drain(()), left),
        steps::Next::Close => After::Close,
        _ => After::Stop,
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == config.write_timeout))]
pub(super) fn write(config: &ServerConfig) -> Duration {
    limit(Wait::Write, config)
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == config.drain_timeout))]
pub(super) fn drain_limit(_drain: &Drain, config: &ServerConfig) -> Duration {
    limit(Wait::Drain, config)
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == Ok(true) <==> result == Ok(Ok(true)),
    match result { Ok(r) => out == r, Err(_) => out == Ok(false) },
))]
pub(super) fn drained<E, X>(result: Result<Result<bool, E>, X>) -> Result<bool, E> {
    match result {
        Ok(done) => done,
        Err(_) => Ok(false),
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (half_closed || (unread && !until_close)),
))]
pub(super) fn discard_after_close(half_closed: bool, unread: bool, until_close: bool) -> bool {
    half_closed || (unread && !until_close)
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out <= config.drain_timeout,
    match elapsed {
        Some(t) if t < config.drain_timeout => out + t == config.drain_timeout,
        _ => out == 0,
    },
))]
pub(super) fn linger(config: &ServerConfig, elapsed: Option<Duration>) -> Duration {
    limit(Wait::Linger(elapsed), config)
}

#[cfg_attr(verus_only, verus_spec(ensures
    *final(total) == if *old(total) + elapsed > u128::MAX { u128::MAX as int } else { *old(total) + elapsed },
))]
pub(crate) fn charge(total: &mut Duration, elapsed: Duration) {
    *total = total.saturating_add(elapsed);
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out <= limit,
    match allowance {
        Some(t) if blocked < t => out + blocked <= t && (out == limit || out + blocked == t),
        Some(_) => out == 0,
        None => out == limit,
    },
))]
pub(crate) fn paced(limit: Duration, allowance: Option<Duration>, blocked: Duration) -> Duration {
    match allowance {
        Some(t) => limit.min(t.saturating_sub(blocked)),
        None => limit,
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out.is_some() == (done && !shutdown)))]
pub(super) fn resume(_drain: Drain, done: bool, shutdown: bool) -> Option<Head> {
    if steps::reuse(done, shutdown) {
        Some(Head(()))
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out <= config.body_timeout,
    out == 0 <==> config.body_timeout == 0 || waited >= rate || waited >= config.body_total_timeout,
    out > 0 ==> waited + out <= rate && waited + out <= config.body_total_timeout,
    out == config.body_timeout || waited + out >= rate || waited + out >= config.body_total_timeout,
))]
pub(super) fn body(config: &ServerConfig, rate: Duration, waited: Duration) -> Duration {
    limit(Wait::Body(rate, waited), config)
}
