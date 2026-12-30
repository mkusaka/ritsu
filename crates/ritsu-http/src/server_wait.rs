//! Linear permits for the connection loop. Dropping one ends the history.
use super::{steps, Duration, ServerConfig};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Head(());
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

#[cfg_attr(verus_only, verus_spec())]
pub(super) fn first() -> Head {
    Head(())
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == config.idle_timeout))]
pub(super) fn idle(_head: &Head, config: &ServerConfig) -> Duration {
    config.idle_timeout
}

#[cfg_attr(verus_only, verus_spec(out => ensures out.0 == config.header_timeout))]
pub(super) fn scan(_head: Head, config: &ServerConfig) -> (Duration, Parsed) {
    (config.header_timeout, Parsed(()))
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
    config.write_timeout
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == config.drain_timeout))]
pub(super) fn drain_limit(_drain: &Drain, config: &ServerConfig) -> Duration {
    config.drain_timeout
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
    config
        .body_total_timeout
        .min(rate)
        .saturating_sub(waited)
        .min(config.body_timeout)
}
