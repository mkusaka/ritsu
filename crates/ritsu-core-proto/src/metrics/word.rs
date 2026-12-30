//! One atomic sample: previous/publisher (7 bits each), runnable/poll
//! microseconds (24 bits each), a reserved bit and the occupied bit.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const MAX_US: u64 = 0xff_ffff;

#[cfg_attr(verus_only, verus_spec(out => ensures out <= MAX_US,
    out == if ns / 1000 <= MAX_US { ns / 1000 } else { MAX_US },
))]
fn micros(ns: u64) -> u64 {
    (ns / 1000).min(MAX_US)
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out & 127 == previous & 127,
    (out >> 7) & 127 == publisher & 127,
    (out >> 14) <= MAX_US,
    (out >> 14) == if delay / 1000 <= MAX_US { delay / 1000 } else { MAX_US },
))]
pub(super) fn route(previous: u64, publisher: u64, delay: u64) -> u64 {
    let us = micros(delay);
    let route = (previous & 127) | ((publisher & 127) << 7) | (us << 14);
    #[cfg(verus_only)]
    proof! {
        assert(route & 127 == previous & 127 && (route >> 7) & 127 == publisher & 127
            && route >> 14 == us) by(bit_vector)
            requires route == (previous & 127) | ((publisher & 127) << 7) | (us << 14), us <= 0xff_ffff;
    }
    route
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires route >> 38 == 0,
    ensures out & 0x3f_ffff_ffff == route,
        (out >> 38) & MAX_US == if poll / 1000 <= MAX_US { poll / 1000 } else { MAX_US },
        out >> 62 == 2,
))]
pub(super) fn complete(route: u64, poll: u64) -> u64 {
    let us = micros(poll);
    let pair = (1u64 << 63) | route | (us << 38);
    #[cfg(verus_only)]
    proof! {
        assert(pair & 0x3f_ffff_ffff == route && (pair >> 38) & 0xff_ffff == us
            && pair >> 62 == 2) by(bit_vector)
            requires pair == (1u64 << 63) | route | (us << 38), route >> 38 == 0, us <= 0xff_ffff;
    }
    pair
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out@ == seq![pair & 127, (pair >> 7) & 127, (pair >> 14) & MAX_US, (pair >> 38) & MAX_US],
))]
pub(super) fn fields(pair: u64) -> [u64; 4] {
    [
        pair & 127,
        (pair >> 7) & 127,
        (pair >> 14) & MAX_US,
        (pair >> 38) & MAX_US,
    ]
}
