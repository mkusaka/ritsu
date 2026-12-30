//! Poll one batch while the sender is exclusively borrowed. The session may
//! acquire more control records between two collections.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// Histories count bytes, including any progress hidden by a pending write.
pub(super) uninterp spec fn queued<C>(conn: C) -> Seq<u8>;
pub(super) uninterp spec fn accepted<S>(s: S) -> Seq<u8>;
// The record queue returned under the admission guard, including control traffic.
pub(super) uninterp spec fn encoded<S>(before: S, prefix: Seq<u8>) -> Seq<u8>;
pub(super) uninterp spec fn offered<P>(parts: Seq<P>) -> Seq<u8>;
pub(super) uninterp spec fn collected<S>(s: S) -> Seq<u8>;
pub(super) uninterp spec fn sent<S>(s: S) -> Seq<u8>;
pub(super) uninterp spec fn remaining<S>(s: S) -> Seq<u8>;
pub(super) uninterp spec fn failed<S>(s: S) -> bool;
pub(super) uninterp spec fn idle<S>(s: S) -> bool;
pub(super) uninterp spec fn staged<S>(s: S) -> bool;
pub(super) uninterp spec fn closed<S>(s: S) -> bool;

pub(super) open spec fn intact<S>(s: S) -> bool {
    !staged(s) && (failed(s) || collected(s) == sent(s) + remaining(s))
}
pub(super) open spec fn unchanged<S>(a: S, b: S) -> bool {
    sent(a) == sent(b) && remaining(a) == remaining(b) && collected(a) == collected(b)
    && failed(a) == failed(b) && idle(a) == idle(b) && staged(a) == staged(b) && closed(a) == closed(b)
}
}

/// The session lock excludes concurrent production during this drain.
#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Queue: Sized {
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (queued(*self).len() > 0)))]
    fn wants_write(&self) -> bool;

    #[cfg_attr(verus_only, verus_spec(
        requires queued(*old(self)).len() > 0,
        ensures queued(*final(self)).len() < queued(*old(self)).len(),
            final(buffer)@ + queued(*final(self)) == old(buffer)@ + queued(*old(self)),
            old(buffer)@.is_prefix_of(final(buffer)@),
    ))]
    fn append(&mut self, buffer: &mut Vec<u8>);
}

#[cfg_attr(verus_only, verus_spec(ensures
    queued(*final(conn)).len() == 0,
    final(buffer)@ == old(buffer)@ + queued(*old(conn)),
))]
pub(super) fn drain<C: Queue>(conn: &mut C, buffer: &mut Vec<u8>) {
    #[cfg_attr(verus_only, verus_spec(
        invariant buffer@ + queued(*conn) == old(buffer)@ + queued(*old(conn)),
        decreases queued(*conn).len(),
    ))]
    while conn.wants_write() {
        conn.append(buffer);
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Records: Sized {
    type Guard;

    #[cfg_attr(verus_only, verus_spec(ready =>
        requires !staged(*old(self)),
        ensures !staged(*final(self)), idle(*final(self)) == ready,
            accepted(*final(self)) == accepted(*old(self)), closed(*final(self)) == closed(*old(self)),
            collected(*final(self)) == collected(*old(self)),
            failed(*old(self)) ==> failed(*final(self)), failed(*final(self)) ==> ready,
            !failed(*final(self)) ==> sent(*final(self)) + remaining(*final(self)) == sent(*old(self)) + remaining(*old(self)),
            !failed(*final(self)) ==> sent(*old(self)).is_prefix_of(sent(*final(self))),
            ready ==> remaining(*final(self)).len() == 0,
    ))]
    fn poll_idle(&mut self) -> bool;

    #[cfg_attr(verus_only, verus_spec(out => ensures out == failed(*self)))]
    fn failed(&self) -> bool;

    #[cfg_attr(verus_only, verus_spec(more =>
        requires idle(*old(self)), !failed(*old(self)), !staged(*old(self)), remaining(*old(self)).len() == 0,
        ensures idle(*final(self)), !failed(*final(self)), staged(*final(self)) == more,
            accepted(*final(self)) == accepted(*old(self)), closed(*final(self)) == closed(*old(self)),
            sent(*final(self)) == sent(*old(self)),
            collected(*final(self)) == collected(*old(self)) + remaining(*final(self)),
            more == (remaining(*final(self)).len() > 0),
            guard.is_some() && !closed(*old(self)) ==> remaining(*final(self)) == queued(guard.unwrap()),
    ))]
    fn collect(&mut self, guard: Option<Self::Guard>) -> bool;

    #[cfg_attr(verus_only, verus_spec(
        requires idle(*old(self)), !failed(*old(self)), staged(*old(self)),
        ensures !idle(*final(self)), !failed(*final(self)), !staged(*final(self)),
            accepted(*final(self)) == accepted(*old(self)), closed(*final(self)) == closed(*old(self)),
            collected(*final(self)) == collected(*old(self)), sent(*final(self)) == sent(*old(self)),
            remaining(*final(self)) == remaining(*old(self)),
    ))]
    fn start(&mut self);
}

/// Partial correctness: a concurrent reader may keep queuing alerts.
#[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
#[cfg_attr(verus_only, verus_spec(ready =>
    requires intact(*old(io)),
    ensures intact(*final(io)), ready == idle(*final(io)),
        accepted(*final(io)) == accepted(*old(io)), closed(*final(io)) == closed(*old(io)),
        failed(*old(io)) ==> failed(*final(io)), failed(*final(io)) ==> ready,
        ready ==> remaining(*final(io)).len() == 0,
        collected(*old(io)).is_prefix_of(collected(*final(io))),
        !failed(*final(io)) ==> sent(*old(io)).is_prefix_of(sent(*final(io))),
))]
pub(super) fn records<S: Records>(io: &mut S) -> bool {
    #[cfg_attr(verus_only, verus_spec(invariant
        intact(*io), accepted(*io) == accepted(*old(io)), closed(*io) == closed(*old(io)),
        failed(*old(io)) ==> failed(*io), collected(*old(io)).is_prefix_of(collected(*io)),
        !failed(*io) ==> sent(*old(io)).is_prefix_of(sent(*io)),
    ))]
    loop {
        if !io.poll_idle() {
            return false;
        }
        if io.failed() || !io.collect(None) {
            return true;
        }
        io.start();
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Writer<P, E>: Records {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.is_ok() ==> !closed(*self)))]
    fn writable(&self) -> Result<(), E>;

    #[cfg_attr(verus_only, verus_spec(out => ensures
        unchanged(*old(self), *final(self)), accepted(*final(self)) == accepted(*old(self)),
        out.is_err() == failed(*old(self)),
    ))]
    fn check(&mut self) -> Result<(), E>;

    #[cfg_attr(verus_only, verus_spec(out =>
        requires idle(*old(self)), !closed(*old(self)), !failed(*old(self)), remaining(*old(self)).len() == 0,
        ensures unchanged(*old(self), *final(self)),
            match out.0 {
                Ok(n) => n <= 64 * 1024 && n <= offered(parts@).len()
                    && accepted(*final(self)) == accepted(*old(self)) + offered(parts@).take(n as int)
                    && queued(out.1) == encoded(*old(self), offered(parts@).take(n as int)),
                Err(_) => accepted(*final(self)) == accepted(*old(self)),
            },
    ))]
    fn accept(&mut self, parts: &[P]) -> (Result<usize, E>, Self::Guard);
}

// Include the entire queue at acceptance, even if the first poll blocks
// or a concurrent read adds control records before the next collection.
#[cfg_attr(verus_only, verus_spec(ready =>
    requires intact(*old(io)), idle(*old(io)), !failed(*old(io)), !closed(*old(io)),
        remaining(*old(io)).len() == 0,
    ensures intact(*final(io)), ready == idle(*final(io)), accepted(*final(io)) == accepted(*old(io)),
        (collected(*old(io)) + queued(guard)).is_prefix_of(collected(*final(io))),
        !failed(*final(io)) ==> sent(*old(io)).is_prefix_of(sent(*final(io))),
))]
fn first_batch<S: Records>(io: &mut S, guard: S::Guard) -> bool {
    if !io.collect(Some(guard)) {
        return true;
    }
    io.start();
    records(io)
}

/// No path to Pending after acceptance. A synchronous send error can mask
/// acceptance, but then every subsequent attempt must fail.
#[cfg_attr(verus_only, verus_spec(out =>
    requires intact(*old(io)),
    ensures intact(*final(io)), failed(*old(io)) ==> failed(*final(io)),
        collected(*old(io)).is_prefix_of(collected(*final(io))),
        !failed(*final(io)) ==> sent(*old(io)).is_prefix_of(sent(*final(io))),
        (closed(*old(io)) || failed(*old(io))) ==> out.is_some() && out.unwrap().is_err() && accepted(*final(io)) == accepted(*old(io)),
        match out {
            None => accepted(*final(io)) == accepted(*old(io)),
            Some(Err(_)) => failed(*final(io)) || accepted(*final(io)) == accepted(*old(io)),
            Some(Ok(n)) => !failed(*final(io)) && n <= 64 * 1024 && n <= offered(parts@).len()
                && accepted(*final(io)) == accepted(*old(io)) + offered(parts@).take(n as int)
                && (exists|cut: S| accepted(cut) == accepted(*old(io))
                    && collected(*old(io)).is_prefix_of(collected(cut))
                    && (collected(cut) + #[trigger] encoded(cut, offered(parts@).take(n as int))).is_prefix_of(collected(*final(io)))),
        },
))]
pub(super) fn write<P, E, S: Writer<P, E>, H>(
    _complete: &super::steps::Complete<H>,
    io: &mut S,
    parts: &[P],
) -> Option<Result<usize, E>> {
    if let Err(error) = io.writable() {
        return Some(Err(error));
    }
    if !records(io) {
        return None;
    }
    if let Err(error) = io.check() {
        return Some(Err(error));
    }
    // Even an acceptance error can queue a close. Release the guard before start.
    let (result, guard) = io.accept(parts);
    let _ = first_batch(io, guard);
    if let Err(error) = io.check() {
        return Some(Err(error));
    }
    Some(result)
}
