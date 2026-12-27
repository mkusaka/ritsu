//! Event stores the oldest waiter inline. A cancelled head can leave a
//! hole before older overflow tickets, so only fill it on an empty queue.
use super::{book, detach, extract, next_ticket, poll_listener, withdraw};
#[cfg(verus_only)]
use super::{fifo, fresh, members};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

pub(super) type Head<W> = Option<(u128, W)>;
pub(super) type Tail<W> = BTreeMap<u128, W>;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        fresh(members(*old(head),old(tail)@),*old(next)),*old(next)<u128::MAX,
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        out==*old(next),*final(next)==out+1,
        fresh(members(*final(head),final(tail)@),*final(next)),
        members(*final(head),final(tail)@)==members(*old(head),old(tail)@).insert(out,value),
))]
#[allow(clippy::let_and_return)] // The proof uses the result before returning it.
pub(super) fn subscribe_event<W>(
    head: &mut Head<W>,
    tail: &mut Tail<W>,
    next: &mut u128,
    value: W,
) -> u128 {
    #[cfg(verus_only)]
    proof! {
        assert forall|j:u128| #[trigger] tail@.contains_key(j) implies j < *next by {
            assert(members(*head,tail@).contains_key(j));
        }
        assert(head.is_some() ==> members(*head,tail@).contains_key(head.unwrap().0));
    }
    let id = if head.is_none() && tail.is_empty() {
        let id = *next;
        *next = next_ticket(id).unwrap();
        *head = Some((id, value));
        id
    } else {
        book(tail, next, value)
    };
    #[cfg(verus_only)]
    proof! {
        assert(members(*head,tail@) =~= members(*old(head),old(tail)@).insert(id,value));
    }
    id
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),*old(id)<u128::MAX,
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        members(*final(head),final(tail)@).dom()==members(*old(head),old(tail)@).dom(),
        if members(*old(head),old(tail)@).contains_key(*old(id)) {
            *final(id)==*old(id) && out==Ok::<W,W>(members(*old(head),old(tail)@)[*old(id)])
            && members(*final(head),final(tail)@)==members(*old(head),old(tail)@).insert(*old(id),value)
        } else {
            *final(id)==u128::MAX && out==Err::<W,W>(value)
            && members(*final(head),final(tail)@)==members(*old(head),old(tail)@)
        },
))]
#[allow(clippy::let_and_return)] // The proof uses the result before returning it.
pub(super) fn refresh_event<W>(
    head: &mut Head<W>,
    tail: &mut Tail<W>,
    id: &mut u128,
    value: W,
) -> Result<W, W> {
    let out = match head {
        Some((ticket, stored)) => {
            if *ticket == *id {
                let mut prior = value;
                std::mem::swap(stored, &mut prior);
                Ok(prior)
            } else {
                poll_listener(tail, id, value)
            }
        }
        None => poll_listener(tail, id, value),
    };
    #[cfg(verus_only)]
    proof! {
        assert(members(*head,tail@).dom() =~= members(*old(head),old(tail)@).dom());
        assert(out.is_ok() ==> members(*head,tail@) =~= members(*old(head),old(tail)@).insert(*old(id),value));
    }
    out
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        members(*final(head),final(tail)@)==members(*old(head),old(tail)@).remove(id),
        out==if members(*old(head),old(tail)@).contains_key(id) {
            Some(members(*old(head),old(tail)@)[id]) } else { None },
))]
#[allow(clippy::let_and_return)] // The proof uses the result before returning it.
pub(super) fn cancel_event<W>(head: &mut Head<W>, tail: &mut Tail<W>, id: u128) -> Option<W> {
    let out = if matches!(&*head, Some((ticket, _)) if *ticket == id) {
        Some(head.take().unwrap().1)
    } else {
        withdraw(tail, id)
    };
    #[cfg(verus_only)]
    proof! {
        assert(members(*head,tail@) =~= members(*old(head),old(tail)@).remove(id));
    }
    out
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        match out {
            Some((id,w))=>members(*old(head),old(tail)@).contains_key(id) &&
                w==members(*old(head),old(tail)@)[id] &&
                members(*final(head),final(tail)@)==members(*old(head),old(tail)@).remove(id) &&
                forall|j:u128| #[trigger] members(*old(head),old(tail)@).contains_key(j) ==> id<=j,
            None=>members(*old(head),old(tail)@)==Map::<u128,W>::empty() && members(*final(head),final(tail)@)==Map::<u128,W>::empty()
        },
))]
#[allow(clippy::let_and_return)] // The proof uses the result before returning it.
pub(super) fn select_event<W>(head: &mut Head<W>, tail: &mut Tail<W>) -> Head<W> {
    let out = if head.is_some() {
        head.take()
    } else {
        extract(tail)
    };
    #[cfg(verus_only)]
    proof! {
        assert(out.is_some() ==> members(*head,tail@) =~= members(*old(head),old(tail)@).remove(out.unwrap().0));
    }
    out
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),btree_map_wf(&out.1),
        fifo(out.0,out.1@),members(out.0,out.1@)==members(*old(head),old(tail)@),
        members(*final(head),final(tail)@)==Map::<u128,W>::empty(),
))]
pub(super) fn detach_event<W>(head: &mut Head<W>, tail: &mut Tail<W>) -> (Head<W>, Tail<W>) {
    (head.take(), detach(tail))
}
