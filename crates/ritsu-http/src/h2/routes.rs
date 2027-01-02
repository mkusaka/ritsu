//! Driver rows outlive protocol rows when a terminal flush or join is pending.
#![deny(clippy::unwrap_used)]
use super::{
    locked,
    slot::Slot,
    streams::{Action, Error},
    Key, Streams,
};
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
    pub check_grant: bool,
    pub notify_input: bool,
    pub expires: u64,
}

type Rows<M, R, H, C> = VecDeque<Row<M, R, H, C>>;

#[cfg_attr(verus_only, verus_spec(r => ensures
    r == (Row { key, mail, request, command, expires, child: None, receipt: None,
        finished: false, offset: 0, draining: false, check_grant: false, notify_input: false }),
))]
pub(super) fn open<M: Shutdown<H>, R, H, C>(
    key: Key,
    mail: M,
    request: Option<R>,
    command: Option<C>,
    expires: u64,
) -> Row<M, R, H, C> {
    Row {
        key,
        mail,
        request,
        command,
        expires,
        child: None,
        receipt: None,
        finished: false,
        offset: 0,
        draining: false,
        check_grant: false,
        notify_input: false,
    }
}

#[cfg_attr(verus_only, verus_spec(ensures
    *final(row) == (Row { child: None, ..*old(row) }),
))]
pub(super) fn joined<M: Shutdown<H>, R, H, C>(row: &mut Row<M, R, H, C>) {
    row.child = None;
}

// A handler may hand off its endpoint before joining.
#[cfg_attr(verus_only, verus_spec(r => ensures r == (row.child.is_none() && returned)))]
pub(super) fn done<M: Shutdown<H>, R, H, C>(row: &Row<M, R, H, C>, returned: bool) -> bool {
    row.child.is_none() && returned
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Collect {
    pub close: bool,
    pub fallback: bool,
    pub load: bool,
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.close == (*slot == Slot::Closed || now >= row.expires || (row.child.is_none() && returned && row.finished)),
    r.fallback == (!r.close && row.child.is_none() && returned && !started && *slot == Slot::Empty),
    r.load == (!r.close && row.command.is_none() && row.offset == 0 && row.receipt.is_none() && !row.finished),
))]
pub(super) fn collect<M: Shutdown<H>, R, H, C>(
    row: &Row<M, R, H, C>,
    slot: &Slot<C>,
    now: u64,
    returned: bool,
    started: bool,
) -> Collect {
    let returned = done(row, returned);
    let close = super::request_pages::retire(slot, now, row.expires, returned, row.finished);
    Collect {
        close,
        // A queued or selected 100 Continue still needs a final response.
        fallback: !close && returned && !started && matches!(slot, Slot::Empty),
        load: !close
            && row.command.is_none()
            && row.offset == 0
            && row.receipt.is_none()
            && !row.finished,
    }
}

#[cfg_attr(verus_only, verus_spec(r => requires streams::valid(*old(s)),
    ensures streams::valid(*final(s)), r.is_ok() ==> streams::stale_key(*final(s),key),
        if r.is_err() || streams::stale_key(*old(s),key) { final(q)@ == old(q)@ }
        else { final(q)@ == old(q)@.push(Action::Reset(key_id(key),
            if refused { Error::Refused } else if streams::local_end(*old(s),key) { Error::NoError } else { Error::Cancel })) },
))]
pub(super) fn cancel(
    s: &mut Streams,
    q: &mut VecDeque<Action<'static>>,
    key: Key,
    refused: bool,
) -> Result<(), Error> {
    if let Action::Reset(id, error) = s.cancel(key)? {
        q.push_back(Action::Reset(
            id,
            if refused { Error::Refused } else { error },
        ));
    }
    Ok(())
}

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

/// The identifier of the first GOAWAY of a retiring connection. It refuses nothing.
#[cfg_attr(verus_only, verus_verify)]
pub(super) const NOTICE: u32 = 0x7fff_ffff;
/// The longest wait for the reply to the PING behind that GOAWAY, in milliseconds.
#[cfg_attr(verus_only, verus_verify)]
pub(super) const ROUND_TRIP: u64 = 10_000;

#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub(super) enum Age {
    /// The tick at which the connection is too old.
    Young(u64),
    /// Told to leave. The final cut is due at this tick at the latest.
    Noticed(u64),
    Cut,
}

// RFC 9113, section 6.8: announce, allow one round trip, then cut. The peer only
// supplies `ack`, which can shorten the round trip and nothing else.
#[cfg_attr(verus_only, verus_spec(
    requires streams::valid(*old(s)), *old(closed) == streams::stopped(*old(s)),
    ensures streams::valid(*final(s)), *final(closed) == streams::stopped(*final(s)),
        match *old(age) {
            Age::Young(due) => *final(s) == *old(s) && *final(closed) == *old(closed)
                && if !*old(closed) && now >= due {
                    *final(last) == Some(NOTICE) && *final(age) == Age::Noticed(
                        if now + ROUND_TRIP <= u64::MAX { (now + ROUND_TRIP) as u64 } else { u64::MAX })
                } else { *final(last) == *old(last) && *final(age) == *old(age) },
            Age::Noticed(due) => if ack || now >= due {
                    *final(age) == Age::Cut && *final(closed)
                        && (*old(closed) ==> *final(s) == *old(s) && *final(last) == *old(last))
                        && (!*old(closed) ==> *final(last) == Some(streams::dispatched(*old(s)))
                            && *final(last) == Some(streams::cut(*final(s))))
                } else {
                    *final(age) == *old(age) && *final(s) == *old(s) && *final(closed) == *old(closed)
                        && *final(last) == *old(last)
                },
            Age::Cut => *final(age) == *old(age) && *final(s) == *old(s)
                && *final(closed) == *old(closed) && *final(last) == *old(last),
        },
))]
pub(super) fn retire(
    age: &mut Age,
    s: &mut Streams,
    closed: &mut bool,
    last: &mut Option<u32>,
    now: u64,
    ack: bool,
) {
    match *age {
        Age::Young(due) if !*closed && now >= due => {
            *last = Some(NOTICE);
            *age = Age::Noticed(now.saturating_add(ROUND_TRIP));
        }
        Age::Noticed(due) if ack || now >= due => {
            stop(s, closed, last);
            *age = Age::Cut;
        }
        _ => (),
    }
}

// The next tick at which the age needs a turn. A closed connection is not announced.
#[cfg_attr(verus_only, verus_spec(r => ensures
    r == match age {
        Age::Young(due) => if closed { u64::MAX } else { due },
        Age::Noticed(due) => due,
        Age::Cut => u64::MAX,
    },
))]
pub(super) fn age_due(age: Age, closed: bool) -> u64 {
    match age {
        Age::Young(due) if !closed => due,
        Age::Noticed(due) => due,
        _ => u64::MAX,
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
#[expect(
    clippy::unwrap_used,
    reason = "retire_row requires i < live.len() and removes that exact row"
)]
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
    r.is_some() ==> r == Some(&old(row).mail) && *final(row) == (Row { receipt: None, finished: true, ..*old(row) }),
    r.is_none() ==> *final(row) == *old(row),
    final(row).key == old(row).key, final(row).mail == old(row).mail,
))]
pub(super) fn claim<M: Shutdown<H>, R, H, C>(
    row: &mut Row<M, R, H, C>,
    flushed: u64,
) -> Option<&M> {
    if locked::take_covered(&mut row.receipt, flushed) {
        // Record the flush before publishing or cancelling the unread upload.
        row.finished = true;
        Some(&row.mail)
    } else {
        None
    }
}
