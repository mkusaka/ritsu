//! The hands between publication, claiming a sleeper and ringing its bell.
use super::{token, Bed, Bits, Queued, SeqCst, Word};
#[cfg(verus_only)]
use vstd::prelude::*;

/// The caller took the bit of this worker, so nobody else will wake it.
#[must_use = "the worker sleeps, and nobody else will wake it"]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Wake {
    pub(super) worker: usize,
}

/// The token of a parked worker was set. It may not look at the token before it is rung.
#[must_use = "the worker does not notice its token"]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Ring {
    pub(super) worker: usize,
}

/// Where to ring.
#[must_use = "the worker does not notice its token"]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct RingAt {
    pub(crate) worker: usize,
    /// It waits in the event queue, and not for its bell.
    pub(crate) in_queue: bool,
}

/// The worker does not sleep, or somebody else wakes it already.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Busy(());

#[cfg_attr(verus_only, verus_spec(out => requires mark.target() < 64,
    ensures out.is_ok() == (old(bits).value & (1u64 << mark.target()) != 0),
        out is Ok ==> out->Ok_0.worker == mark.target(),
        final(bits).value == old(bits).value & !(1u64 << mark.target())))]
pub(super) fn tell(bits: &mut Bits<'_>, mark: Queued) -> Result<Wake, Busy> {
    take_asleep(bits, mark.worker).ok_or(Busy(()))
}

#[cfg_attr(verus_only, verus_spec(out => requires worker < 64,
    ensures out.is_some() == (old(bits).value & (1u64 << worker) != 0),
        out is Some ==> out->0.worker == worker,
        final(bits).value == old(bits).value & !(1u64 << worker)))]
pub(super) fn take_asleep(bits: &mut Bits<'_>, worker: usize) -> Option<Wake> {
    let was = token::claim(bits, worker);
    was.then_some(Wake { worker })
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.is_some() == (old(word).value == 1), final(word).value == 2,
    out is Some ==> out->0.worker == worker))]
pub(super) fn set_token(word: &mut Word<'_>, worker: usize) -> Option<Ring> {
    let was_parked = token::set(word);
    was_parked.then_some(Ring { worker })
}

#[cfg_attr(verus_only, verus_spec(ensures final(bed).value == in_queue))]
pub(super) fn make_bed(bed: &mut Bed<'_>, in_queue: bool) {
    bed.store(in_queue, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(out => ensures out.worker == ring.worker, out.in_queue == bed.value))]
pub(super) fn find(bed: Bed<'_>, ring: Ring) -> RingAt {
    RingAt {
        worker: ring.worker,
        in_queue: bed.load(SeqCst),
    }
}
