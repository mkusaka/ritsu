//! One poll under the unsplit transport lock. No waker runs here.
use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

// The caller writes the returned slot after this function has returned.
#[cfg_attr(verus_only, verus_spec(slot =>
    requires side < 2,
    ensures *slot == old(waiting)@[side as int],
        final(waiting)@ == old(waiting)@.update(side as int, *final(slot)),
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
