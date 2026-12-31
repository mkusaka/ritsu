//! One poll under the unsplit transport lock. No waker runs here.
use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

// Swap the whole option so no destructor runs under the transport lock.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == *old(place), *final(place) == incoming,
    opens_invariants none
    no_unwind
))]
fn exchange<T>(place: &mut Option<T>, mut incoming: Option<T>) -> Option<T> {
    std::mem::swap(place, &mut incoming);
    incoming
}

// The caller writes the returned slot after this function has returned.
#[cfg_attr(verus_only, verus_spec(slot =>
    requires side < 2,
    ensures *slot == old(waiting)@[side as int],
        final(waiting)@ == old(waiting)@.update(side as int, *final(slot)),
    opens_invariants none
    no_unwind
))]
fn waiter<W>(waiting: &mut [Option<W>; 2], side: usize) -> &mut Option<W> {
    &mut waiting[side]
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires side < 2, old(new).is_some(),
    ensures out.1 == old(waiting)@[side as int],
        if old(stream).is_some() && (*old(next) == None || *old(next) == Some(side)) {
            &&& out.0 == Poll::Ready(old(stream)->0) && out.2 == None
            &&& *final(stream) == None && *final(next) == None
            &&& *final(new) == *old(new) && *final(holder) == *old(holder)
            &&& final(waiting)@ == old(waiting)@.update(side as int, None)
        } else {
            &&& out.0 == Poll::<S>::Pending && out.2 == *old(holder)
            &&& *final(stream) == *old(stream) && *final(next) == *old(next)
            &&& *final(new) == None && *final(holder) == None
            &&& final(waiting)@ == old(waiting)@.update(side as int, *old(new))
        },
))]
pub(super) fn poll_turn<S, W>(
    stream: &mut Option<S>,
    next: &mut Option<usize>,
    waiting: &mut [Option<W>; 2],
    holder: &mut Option<W>,
    side: usize,
    new: &mut Option<W>,
) -> (Poll<S>, Option<W>, Option<W>) {
    let slot = waiter(waiting, side);
    let old = slot.take();
    if next.is_none() || *next == Some(side) {
        if let Some(stream) = stream.take() {
            *next = None;
            return (Poll::Ready(stream), old, None);
        }
    }
    *slot = new.take();
    (Poll::Pending, old, holder.take())
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires side < 2,
    ensures out.0 == old(waiting)@[side as int],
        if *old(next) == Some(side) {
            &&& *final(next) == None
            &&& out.1 == old(waiting)@[1 - side as int]
            &&& final(waiting)@ == seq![None::<W>, None::<W>]
        } else {
            &&& *final(next) == *old(next) && out.1 == None
            &&& final(waiting)@ == old(waiting)@.update(side as int, None)
        },
    opens_invariants none
    no_unwind
))]
pub(super) fn leave_turn<W>(
    next: &mut Option<usize>,
    waiting: &mut [Option<W>; 2],
    side: usize,
) -> (Option<W>, Option<W>) {
    let own = exchange(waiter(waiting, side), None);
    let notify = match *next {
        Some(owner) if owner == side => {
            *next = None;
            exchange(waiter(waiting, 1 - side), None)
        }
        _ => None,
    };
    #[cfg(verus_only)]
    proof! {
        assert forall|i: int| 0 <= i < 2 && *old(next) == Some(side) implies
            #[trigger] waiting@[i] == None::<W> by { assert(side == 0 || side == 1); }
        if *old(next) == Some(side) { assert(waiting@ =~= seq![None::<W>, None::<W>]); }
    }
    (own, notify)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires side < 2,
    ensures *final(stream) == *old(loan), *final(loan) == None,
        out.0 == *old(stream), out.1 == *old(holder), *final(holder) == None,
        out.2 == old(waiting)@[1 - side as int],
        final(waiting)@ == old(waiting)@.update(1 - side as int, None),
        *final(next) == if out.2 is Some { Some((1 - side) as usize) } else { None },
    opens_invariants none
    no_unwind
))]
pub(super) fn return_loan<S, W>(
    stream: &mut Option<S>,
    loan: &mut Option<S>,
    next: &mut Option<usize>,
    waiting: &mut [Option<W>; 2],
    holder: &mut Option<W>,
    side: usize,
) -> (Option<S>, Option<W>, Option<W>) {
    let prior = exchange(stream, exchange(loan, None));
    let old = exchange(holder, None);
    let opposite = 1 - side;
    let other = exchange(waiter(waiting, opposite), None);
    match other {
        Some(waiter) => {
            *next = Some(opposite);
            (prior, old, Some(waiter))
        }
        None => {
            *next = None;
            (prior, old, None)
        }
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.0 == (reads != seen),
        out.1 == if reads != seen { Some(waker) } else { *old(paused) },
        *final(paused) == if reads != seen { *old(paused) } else { Some(waker) },
    opens_invariants none
    no_unwind
))]
pub(super) fn await_read<W>(
    reads: u64,
    seen: u64,
    paused: &mut Option<W>,
    waker: W,
) -> (bool, Option<W>) {
    if reads != seen {
        (true, Some(waker))
    } else {
        (false, exchange(paused, Some(waker)))
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires side < 2,
    ensures out.0 == (waiting@[1 - side as int] is Some),
        out.1 == if out.0 { Some(waker) } else { *old(holder) },
        *final(holder) == if out.0 { *old(holder) } else { Some(waker) },
    opens_invariants none
    no_unwind
))]
pub(super) fn await_peer<W>(
    waiting: &[Option<W>; 2],
    holder: &mut Option<W>,
    side: usize,
    waker: W,
) -> (bool, Option<W>) {
    match waiting[1 - side] {
        Some(_) => (true, Some(waker)),
        None => (false, exchange(holder, Some(waker))),
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures *final(reads) == (*old(reads) + 1) % (u64::MAX as int + 1),
        out == *old(paused), *final(paused) == None,
    opens_invariants none
    no_unwind
))]
pub(super) fn finish_read<W>(reads: &mut u64, paused: &mut Option<W>) -> Option<W> {
    *reads = reads.wrapping_add(1);
    exchange(paused, None)
}
