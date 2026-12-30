//! Select a wait budget before constructing the timer.
use super::{Duration, ServerConfig};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out => ensures
    idle ==> out == config.idle_timeout,
    !idle ==> out == config.header_timeout,
))]
pub(super) fn head(config: &ServerConfig, idle: bool) -> Duration {
    if idle {
        config.idle_timeout
    } else {
        config.header_timeout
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
