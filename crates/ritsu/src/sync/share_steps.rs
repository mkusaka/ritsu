//! Shares of a lock with many readers or one writer.
//!
//! One queue holds readers and writers in the order in which they came. A share counts from
//! the moment at which it is given, also while its future has not been polled again. A
//! ticket that is missing from the queue therefore holds a share.
use super::wait_steps::{book, first, refresh, withdraw};
#[cfg(verus_only)]
use super::{admitted, cancelled, oldest, polled, room, settled};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// Whether one more share can be given, if nobody is ahead.
#[cfg_attr(verus_only, verus_spec(out => ensures out == room(write, readers, writer)))]
pub(super) fn fits(write: bool, readers: usize, writer: bool) -> bool {
    if write {
        !writer && readers == 0
    } else {
        !writer && readers < usize::MAX
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires room(write, *old(readers), *old(writer)),
    ensures
        *final(readers) == *old(readers) + if write { 0int } else { 1int },
        *final(writer) == write,
))]
pub(super) fn take_share(write: bool, readers: &mut usize, writer: &mut bool) {
    if write {
        *writer = true;
    } else {
        *readers += 1;
    }
}

/// Afterwards the caller has to call [`admit`] until it returns None.
#[cfg_attr(verus_only, verus_spec(
    requires if write { *old(writer) } else { *old(readers) > 0 },
    ensures
        *final(readers) == *old(readers) - if write { 0int } else { 1int },
        *final(writer) == (*old(writer) && !write),
))]
pub(super) fn return_share(write: bool, readers: &mut usize, writer: &mut bool) {
    if write {
        assert!(*writer);
        *writer = false;
    } else {
        assert!(*readers > 0);
        *readers -= 1;
    }
}

/// Take a share without waiting. Nobody may pass those who wait.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(queue),
    ensures
        out == (queue@ == Map::<u128, (bool, W)>::empty() && room(write, *old(readers), *old(writer))),
        if out {
            *final(readers) == *old(readers) + if write { 0int } else { 1int } && *final(writer) == write
        } else {
            *final(readers) == *old(readers) && *final(writer) == *old(writer)
        },
))]
pub(super) fn try_share<W>(
    queue: &BTreeMap<u128, (bool, W)>,
    readers: &mut usize,
    writer: &mut bool,
    write: bool,
) -> bool {
    if first(queue).is_some() || !fits(write, *readers, *writer) {
        return false;
    }
    take_share(write, readers, writer);
    true
}

/// Give a share to the oldest waiter if it fits, and return its observer. A caller that
/// goes on until this returns None gives shares to all readers up to the next writer.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(queue)),
    ensures
        btree_map_wf(final(queue)),
        if out.is_some() {
            &&& exists|id: u128| #[trigger] oldest(old(queue)@, id)
            &&& forall|id: u128| #[trigger] oldest(old(queue)@, id) ==> admitted(
                old(queue)@, *old(readers), *old(writer), id, out.unwrap(),
                final(queue)@, *final(readers), *final(writer))
        } else {
            &&& final(queue)@ == old(queue)@
            &&& *final(readers) == *old(readers) && *final(writer) == *old(writer)
            &&& settled(old(queue)@, *old(readers), *old(writer))
        },
))]
pub(super) fn admit<W>(
    queue: &mut BTreeMap<u128, (bool, W)>,
    readers: &mut usize,
    writer: &mut bool,
) -> Option<W> {
    let id = first(queue)?;
    let write = queue.get(&id).unwrap().0;
    if fits(write, *readers, *writer) {
        take_share(write, readers, writer);
        let (_, observer) = withdraw(queue, id).unwrap();
        #[cfg(verus_only)]
        proof! {
            assert(oldest(old(queue)@, id));
            assert forall|j: u128| #[trigger] oldest(old(queue)@, j) implies j == id by {
                assert(j <= id && id <= j);
            }
        }
        return Some(observer);
    }
    #[cfg(verus_only)]
    proof! {
        assert forall|j: u128| #[trigger] oldest(old(queue)@, j)
            implies !room(old(queue)@[j].0, *old(readers), *old(writer)) by {
            assert(j <= id && id <= j);
        }
    }
    None
}

/// Poll a call. Returns whether it has its share, and an observer to drop.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(queue)),
        old(ticket).is_none() ==> *old(next) < u128::MAX,
        forall|i: u128| #[trigger] old(queue)@.contains_key(i) ==> i < *old(next),
    ensures
        btree_map_wf(final(queue)),
        forall|i: u128| #[trigger] final(queue)@.contains_key(i) ==> i < *final(next),
        *old(next) <= *final(next),
        polled(old(queue)@, *old(next), *old(ticket), *old(readers), *old(writer), write, observer,
            final(queue)@, *final(next), *final(ticket), *final(readers), *final(writer), out),
))]
pub(super) fn poll_share<W>(
    queue: &mut BTreeMap<u128, (bool, W)>,
    next: &mut u128,
    ticket: &mut Option<u128>,
    readers: &mut usize,
    writer: &mut bool,
    write: bool,
    observer: W,
) -> (bool, Option<W>) {
    match *ticket {
        Some(id) => match refresh(queue, id, (write, observer)) {
            Ok((_, old)) => (false, Some(old)),
            Err((_, unused)) => {
                *ticket = None;
                (true, Some(unused))
            }
        },
        None => {
            if try_share(queue, readers, writer, write) {
                return (true, Some(observer));
            }
            *ticket = Some(book(queue, next, (write, observer)));
            (false, None)
        }
    }
}

/// End a pending call. It leaves the queue, or returns a share that it was given. In both
/// cases others can be next, so the caller has to call [`admit`] until it returns None.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(queue)),
        old(ticket).is_some() && !old(queue)@.contains_key(old(ticket).unwrap())
            ==> if write { *old(writer) } else { *old(readers) > 0 },
    ensures
        btree_map_wf(final(queue)), final(ticket).is_none(),
        cancelled(old(queue)@, *old(ticket), *old(readers), *old(writer), write,
            final(queue)@, *final(readers), *final(writer), out),
))]
pub(super) fn cancel_share<W>(
    queue: &mut BTreeMap<u128, (bool, W)>,
    ticket: &mut Option<u128>,
    readers: &mut usize,
    writer: &mut bool,
    write: bool,
) -> Option<W> {
    let id = ticket.take()?;
    match withdraw(queue, id) {
        Some((_, observer)) => Some(observer),
        None => {
            #[cfg(verus_only)]
            proof! { assert(queue@ =~= old(queue)@); }
            return_share(write, readers, writer);
            None
        }
    }
}
