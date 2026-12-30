//! Driver rows outlive protocol rows when a terminal flush or join is pending.
use super::{locked, Key, Streams};
use std::collections::VecDeque;
#[cfg(verus_only)]
use {
    crate::streams::{self, key_id},
    vstd::prelude::*,
};

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Shutdown<H> {
    fn shutdown(&self, child: &mut Option<H>);
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Row<M: Shutdown<H>, R, H, C> {
    pub key: Key,
    pub mail: M,
    pub request: Option<R>,
    pub child: Option<H>,
    pub command: Option<C>,
    pub offset: usize,
    pub receipt: Option<u64>,
    pub finished: bool,
    pub draining: bool,
    pub expires: u64,
}

type Rows<M, R, H, C> = VecDeque<Row<M, R, H, C>>;

#[cfg_attr(verus_only, verus_spec(
    requires streams::valid(*old(s)), *old(closed) == streams::stopped(*old(s)),
    ensures *final(closed), streams::valid(*final(s)), streams::stopped(*final(s)),
        *old(closed) ==> *final(s) == *old(s) && *final(last) == *old(last),
        !*old(closed) ==> *final(last) == Some(streams::dispatched(*old(s)))
            && *final(last) == Some(streams::cut(*final(s))),
))]
pub(super) fn stop(s: &mut Streams, closed: &mut bool, last: &mut Option<u32>) {
    if !*closed {
        *closed = true;
        *last = Some(s.stop());
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r == (abort || (grace.is_some() && now >= grace.unwrap())),
))]
pub(super) fn expired(now: u64, grace: Option<u64>, abort: bool) -> bool {
    abort || matches!(grace, Some(t) if now >= t)
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum First<T> {
    GoAway(u32),
    Control(T),
    Data,
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    old(q)@.len() == 0 ==> r.is_none() && final(q)@ == old(q)@,
    old(q)@.len() > 0 ==> r == Some(old(q)@[0]) && final(q)@ == old(q)@.drop_first(),
))]
pub(super) fn dequeue<T>(q: &mut VecDeque<T>) -> Option<T> {
    q.pop_front()
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    final(last).is_none(),
    old(last).is_some() ==> r == First::GoAway(old(last).unwrap()) && *final(alt) == *old(alt) && final(q)@ == old(q)@,
    old(last).is_none() && !*old(alt) && old(q)@.len() > 0 ==>
        r == First::Control(old(q)@[0]) && *final(alt) && final(q)@ == old(q)@.drop_first(),
    old(last).is_none() && (*old(alt) || old(q)@.len() == 0) ==>
        r == First::<T>::Data && !*final(alt) && final(q)@ == old(q)@,
))]
pub(super) fn first<T>(last: &mut Option<u32>, alt: &mut bool, q: &mut VecDeque<T>) -> First<T> {
    if let Some(id) = last.take() {
        return First::GoAway(id);
    }
    if !*alt {
        if let Some(action) = dequeue(q) {
            *alt = true;
            return First::Control(action);
        }
    }
    *alt = false;
    First::Data
}

#[cfg_attr(verus_only, verus_spec(i => ensures
    i.is_some() ==> i.unwrap() < live@.len() && key_id(live@[i.unwrap() as int].key) == id,
    forall|j:int| 0 <= j < live@.len() && key_id(live@[j].key) == id ==> i.is_some() && i.unwrap() <= j,
))]
pub(super) fn find<M: Shutdown<H>, R, H, C>(live: &Rows<M, R, H, C>, id: u32) -> Option<usize> {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant i <= live@.len(),
        forall|j:int| 0 <= j < i ==> key_id(live@[j].key) != id,
        decreases live@.len() - i))]
    while i < live.len() {
        if live[i].key.id() == id {
            return Some(i);
        }
        i += 1;
    }
    None
}

// A partial grant returns its owner, not output space. A stale ID gets neither.
#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_some() ==> r.unwrap() < old(live)@.len() && key_id(old(live)@[r.unwrap() as int].key) == id,
    r.is_none() ==> final(live)@ == old(live)@,
    r.is_some() ==> final(live)@ == old(live)@.update(r.unwrap() as int, {
        let row = old(live)@[r.unwrap() as int];
        if cmd.is_some() { Row { command: cmd, ..row } } else { row }
    }),
    forall|i:int| 0 <= i < old(live)@.len() && key_id(old(live)@[i].key) == id ==> r.is_some(),
))]
pub(super) fn written<M: Shutdown<H>, R, H, C>(
    live: &mut Rows<M, R, H, C>,
    id: u32,
    cmd: Option<C>,
) -> Option<usize> {
    let i = find(live, id)?;
    if cmd.is_some() {
        live[i].command = cmd;
    }
    Some(i)
}

#[cfg_attr(verus_only, verus_spec(r => requires
    forall|i:int,j:int| 0 <= i < j < live@.len() ==> key_id(live@[i].key) != key_id(live@[j].key),
    ensures r.is_some() ==> r.unwrap() < live@.len() && live@[r.unwrap() as int].key == key,
        forall|j:int| 0 <= j < live@.len() && live@[j].key == key ==> r == Some(j as usize),
))]
pub(super) fn keyed<M: Shutdown<H>, R, H, C>(live: &Rows<M, R, H, C>, key: Key) -> Option<usize> {
    let i = find(live, key.id())?;
    if live[i].key == key {
        Some(i)
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(ensures final(live)@ == old(live)@.push(row)))]
pub(super) fn admit<M: Shutdown<H>, R, H, C>(live: &mut Rows<M, R, H, C>, row: Row<M, R, H, C>) {
    live.push_back(row);
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    if old(live)@.len() == 0 { r.is_none() && final(live)@ == old(live)@ }
    else { r == Some(old(live)@[0]) && final(live)@ == old(live)@.drop_first() },
))]
pub(super) fn exit<M: Shutdown<H>, R, H, C>(
    live: &mut Rows<M, R, H, C>,
) -> Option<Row<M, R, H, C>> {
    live.pop_front()
}

#[cfg_attr(verus_only, verus_spec(ensures final(live)@.len() == 0))]
pub(super) fn teardown<M: Shutdown<H>, R, H, C>(live: &mut Rows<M, R, H, C>) {
    #[cfg(verus_only)]
    proof_decl! { let ghost mut released = Seq::empty(); }
    #[cfg_attr(verus_only, verus_spec(invariant released + live@ == old(live)@,
        ensures live@.len() == 0, decreases live@.len()))]
    while let Some(_row) = exit(live) {
        #[cfg(verus_only)]
        proof! {
            assert(_row == old(live)@[released.len() as int]);
            released = released.push(_row);
            assert(released + live@ =~= old(live)@);
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r => requires i < old(live)@.len(), ensures
    r == old(live)@[i as int], final(live)@ == old(live)@.remove(i as int),
))]
pub(super) fn retire_row<M: Shutdown<H>, R, H, C>(
    live: &mut Rows<M, R, H, C>,
    i: usize,
) -> Row<M, R, H, C> {
    live.remove(i).unwrap()
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_some() ==> key_id(r.unwrap().key) == id && (!pending || r.unwrap().receipt.is_some()),
    r.is_none() ==> final(live)@ == old(live)@,
    r.is_some() ==> exists|i:int| 0 <= i < old(live)@.len() && r == Some(old(live)@[i])
        && final(live)@ == old(live)@.remove(i),
    forall|j:int| 0 <= j < old(live)@.len() && key_id(old(live)@[j].key) == id &&
        (!pending || old(live)@[j].receipt.is_some()) &&
        (forall|k:int| 0 <= k < j ==> key_id(old(live)@[k].key) != id) ==> r == Some(old(live)@[j]),
))]
pub(super) fn reset_row<M: Shutdown<H>, R, H, C>(
    live: &mut Rows<M, R, H, C>,
    id: u32,
    pending: bool,
) -> Option<Row<M, R, H, C>> {
    let i = find(live, id)?;
    if pending && live[i].receipt.is_none() {
        return None;
    }
    Some(retire_row(live, i))
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_some() == (old(row).receipt.is_some() && old(row).receipt.unwrap() <= flushed),
    r.is_some() ==> r == Some(&old(row).mail) && final(row).receipt.is_none(),
    r.is_none() ==> *final(row) == *old(row),
    final(row).key == old(row).key, final(row).mail == old(row).mail,
))]
pub(super) fn claim<M: Shutdown<H>, R, H, C>(
    row: &mut Row<M, R, H, C>,
    flushed: u64,
) -> Option<&M> {
    if locked::take_covered(&mut row.receipt, flushed) {
        Some(&row.mail)
    } else {
        None
    }
}
