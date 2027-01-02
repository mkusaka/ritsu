//! Scalar transitions shared with proofs/h2_streams.rs. Map operations live outside.
#[cfg(verus_only)]
use vstd::prelude::*;

// Advance even on refusal. Removal never mutates this high-water mark.
#[cfg_attr(verus_only, verus_spec(open =>
    ensures open == (id > *old(high) && id <= 2147483647 && id % 2 == 1),
        *final(high) >= *old(high), open ==> *final(high) == id,
        !open ==> *final(high) == *old(high),
    no_unwind
))]
pub(super) fn claim(high: &mut u32, id: u32) -> bool {
    if id <= *high || id > 0x7fff_ffff || id % 2 != 1 {
        return false;
    }
    *high = id;
    true
}

#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == (owner == connection && live == requested),
    no_unwind
))]
pub(super) fn matches(owner: u64, live: u32, connection: u64, requested: u32) -> bool {
    owner == connection && live == requested
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r <= old_cut, r <= last, r == old_cut || r == last,
    no_unwind
))]
pub(super) fn lower(old_cut: u32, last: u32) -> u32 {
    if last < old_cut {
        last
    } else {
        old_cut
    }
}

#[derive(Clone, Copy, Default)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Ends {
    pub local: bool,
    pub remote: bool,
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.local == (was.local || local), r.remote == (was.remote || remote),
        was.local && was.remote ==> r.local && r.remote,
    no_unwind
))]
pub(super) fn finish(was: Ends, local: bool, remote: bool) -> Ends {
    Ends {
        local: was.local || local,
        remote: was.remote || remote,
    }
}

// A release is not a WINDOW_UPDATE until selected for output.
#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Credit {
    pub free: u32,
    pub held: u32,
    pub pending: u32,
}

#[cfg_attr(verus_only, verus_spec(ok =>
    requires old(c).free + old(c).held + old(c).pending <= 2147483647,
    ensures ok == (body <= wire && wire <= old(c).free),
        !ok ==> *final(c) == *old(c),
        ok ==> final(c).free + wire == old(c).free,
        ok ==> final(c).held == old(c).held + body,
        ok ==> final(c).pending + body == old(c).pending + wire,
        final(c).free + final(c).held + final(c).pending == old(c).free + old(c).held + old(c).pending,
    no_unwind
))]
pub(super) fn charge(c: &mut Credit, wire: u32, body: u32) -> bool {
    if body > wire || wire > c.free {
        return false;
    }
    c.free -= wire;
    c.held += body;
    c.pending += wire - body;
    true
}

// Cumulative body offsets make replays inert even after a later DATA frame.
#[cfg_attr(verus_only, verus_spec(r =>
    requires held <= received,
    ensures r <= held,
        through <= received - held || through > received ==> r == 0,
        received - held <= through <= received ==> received - held + r == through,
    no_unwind
))]
pub(super) fn release_count(received: u32, held: u32, through: u32) -> u32 {
    let released = received - held;
    if through > received || through < released {
        0
    } else {
        through - released
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires n <= old(c).held, old(c).free + old(c).held + old(c).pending <= 2147483647,
    ensures final(c).free == old(c).free, final(c).held + n == old(c).held,
        final(c).pending == old(c).pending + n,
    no_unwind
))]
pub(super) fn release(c: &mut Credit, n: u32) {
    c.held -= n;
    c.pending += n;
}

#[cfg_attr(verus_only, verus_spec(due =>
    ensures due == (c.free == 0 || (c.pending > 0 && c.pending >= c.free / 2)),
    no_unwind
))]
pub(super) fn grant_due(c: &Credit) -> bool {
    c.free == 0 || (c.pending > 0 && c.pending >= c.free / 2)
}

#[cfg_attr(verus_only, verus_spec(n =>
    requires old(c).free + old(c).held + old(c).pending <= 2147483647,
    ensures n == old(c).pending, final(c).pending == 0,
        final(c).free == old(c).free + n, final(c).held == old(c).held,
    no_unwind
))]
pub(super) fn grant(c: &mut Credit) -> u32 {
    let n = c.pending;
    c.pending = 0;
    c.free += n;
    n
}

#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == (n == 0 || (n <= *old(conn) && n <= *old(stream))),
        ok ==> *final(conn) + n == *old(conn) && *final(stream) + n == *old(stream),
        !ok ==> *final(conn) == *old(conn) && *final(stream) == *old(stream),
    no_unwind
))]
pub(super) fn debit(conn: &mut i64, stream: &mut i64, n: u32) -> bool {
    let amount = n as i64;
    if amount != 0 && (amount > *conn || amount > *stream) {
        return false;
    }
    *conn -= amount;
    *stream -= amount;
    true
}

#[cfg_attr(verus_only, verus_spec(ok =>
    requires -2147483647 <= *old(window) <= 2147483647,
    ensures ok == (-2147483647 <= *old(window) + add - remove <= 2147483647),
        ok ==> *final(window) == *old(window) + add - remove,
        !ok ==> *final(window) == *old(window),
))]
pub(super) fn adjust(window: &mut i64, add: u32, remove: u32) -> bool {
    let next = *window + add as i64 - remove as i64;
    if !(-0x7fff_ffff..=0x7fff_ffff).contains(&next) {
        return false;
    }
    *window = next;
    true
}
