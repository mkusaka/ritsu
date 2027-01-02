//! Bind each protocol debit or grant to its one irrevocable wire selection.
#![deny(clippy::cast_possible_truncation, clippy::unwrap_used)]
use super::output::*;
use super::{Key, Streams};
#[cfg(verus_only)]
use {crate::streams, vstd::prelude::*};

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn headers<P>(p: P) -> bool;
pub(super) uninterp spec fn terminal<P>(p: P) -> bool;

pub(super) open spec fn left<P>(p: P, pos: usize) -> int {
    if headers(p) { 0 } else { bytes(p).len() - pos }
}

pub(super) open spec fn fits<P>(p: P, n: usize, pending: nat, parts: Chain<P>) -> bool {
    &&& n > 0 || (terminal(p) && bytes(p).len() == 0)
    &&& parts.second.is_none()
    &&& (!headers(p) && n >= 256) || (empty(parts) && pending + n <= 16384)
}

pub(super) open spec fn frame<P>(p: P, pos: usize, k: Key, n: usize) -> Seq<u8> {
    let end = terminal(p) && pos + n == bytes(p).len();
    let flags: u8 = if headers(p) { if end { 5 } else { 4 } } else if end { 1 } else { 0 };
    header(if headers(p) { 1 } else { 0 }, flags, streams::key_id(k), n as int)
        + bytes(p).subrange(pos as int, pos + n)
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Command: Payload {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == headers(*self)))]
    fn headers(&self) -> bool;
    #[cfg_attr(verus_only, verus_spec(r => ensures r == terminal(*self)))]
    fn end(&self) -> bool;
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires old(c).entry(), old(cmd).is_some(), valid(*old(c), *old(p)),
        streams::valid(*old(s)), streams::suffix(*old(s),key,left(old(cmd).unwrap(),*old(pos))),
        *old(pos) <= bytes(old(cmd).unwrap()).len() <= 16384,
        headers(old(cmd).unwrap()) ==> *old(pos) == 0,
        *old(selected) + 9 + bytes(old(cmd).unwrap()).len() - *old(pos) <= u64::MAX,
    ensures valid(*final(c), *final(p)), streams::valid(*final(s)), final(c).debt() == old(c).debt(),
        final(c).entry(),
        *final(receipt) == if r == Some(true) { Some(*final(selected)) } else { *old(receipt) },
        old(p).first.is_some() ==> final(p).first == old(p).first,
        r.is_none() ==> *final(s) == *old(s) && *final(cmd) == *old(cmd) && *final(pos) == *old(pos)
            && *final(c) == *old(c) && *final(p) == *old(p) && *final(selected) == *old(selected),
        r.is_some() ==> ({
            let a = old(cmd).unwrap();
            let n = (*final(selected) - *old(selected) - 9) as usize;
            let done = *old(pos) + n == bytes(a).len();
            let end = done && terminal(a);
            let debit = if headers(a) { 0u32 } else { n as u32 };
            &&& *final(selected) == *old(selected) + 9 + n && *old(pos) + n <= bytes(a).len()
            &&& r == Some(end) && (gather || headers(a) ==> done)
            &&& !headers(a) ==> streams::writable_count(*old(s),key,n as int)
            &&& if !headers(a) || end {
                streams::committed(*old(s),*final(s),key,debit,true) && streams::progress(*old(s),*final(s),key,debit,end)
            } else { *final(s) == *old(s) }
            &&& !end ==> streams::suffix(*final(s),key,bytes(a).len() - *old(pos) - n)
            &&& remaining(*final(c), *final(p)) == remaining(*old(c), *old(p)) + frame(a, *old(pos), key, n)
            &&& *final(selected) - remaining(*final(c), *final(p)).len() == *old(selected) - remaining(*old(c), *old(p)).len()
            &&& *final(cmd) == if done || (!headers(a) && n >= 256) { None } else { Some(a) }
            &&& if !headers(a) && n >= 256 {
                let slot = if old(p).first.is_some() { final(p).second } else { final(p).first };
                &&& slot.is_some() && slot.unwrap().cmd == a && slot.unwrap().id == streams::key_id(key)
                &&& slot.unwrap().pos == *old(pos) && slot.unwrap().end == *old(pos) + n
            } else { *final(p) == *old(p) }
            &&& *final(pos) == if done { 0 } else { *old(pos) + n }
        }),
        ({
            let a = old(cmd).unwrap();
            let n = if headers(a) { bytes(a).len() as usize } else { streams::allowance(*old(s),key) };
            &&& r.is_some() == (fits(a,n,prefix(*old(c)).len(),*old(p)) && (!gather || *old(pos) + n == bytes(a).len()))
            &&& r.is_some() ==> *final(selected) == *old(selected) + 9 + n
        }),
))]
#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::unwrap_used,
    reason = "select requires a queued command that stays present until ownership transfers"
)]
pub(super) fn select<P: Command>(
    c: &mut Batch,
    p: &mut Chain<P>,
    selected: &mut u64,
    s: &mut Streams,
    (key, gather): (Key, bool),
    cmd: &mut Option<P>,
    pos: &mut usize,
    receipt: &mut Option<u64>,
) -> Option<bool> {
    let current = cmd.as_ref().unwrap();
    let headers = current.headers();
    let n = if headers {
        #[cfg(verus_only)]
        proof! { streams::header_room(*s, key); }
        current.data().len()
    } else {
        let n = s.writable(key) as usize;
        #[cfg(verus_only)]
        proof! { streams::selection(*s, key, left(*current, *pos), n as int); }
        n
    };
    #[cfg(verus_only)]
    proof! { assert(*pos + n <= bytes(*current).len()); }
    let done = *pos + n == current.data().len();
    let chain = !headers && n >= 256;
    if (gather && !done)
        || (n == 0 && !(current.end() && current.data().is_empty()))
        || p.second.is_some()
        || (!chain && (p.first.is_some() || pending(c, p) + n > 16384))
    {
        return None;
    }
    let end = done && current.end();
    if !headers || end {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Streams::writable proves n <= 16384 on the DATA path"
        )]
        let ok = s.commit(key, if headers { 0 } else { n as u32 }, end);
        #[cfg(verus_only)]
        proof! {
            streams::debit(*old(s), *s, key, left(*current, *pos), if headers { 0 } else { n as u32 }, end, ok);
        }
        assert!(ok, "reserved stream credit");
    }
    let id = key.id();
    if chain {
        data(selected, p, id, end, cmd.take().unwrap(), *pos, n);
    } else {
        let ty = if headers { 1u8 } else { 0u8 };
        let flags = 4 * ty + if end { 1 } else { 0 };
        #[cfg(verus_only)]
        proof! { crate::response_shape(ty, flags, id, bytes(*current).subrange(*pos as int, *pos + n)); }
        send(c, selected, ty, flags, id, &current.data()[*pos..*pos + n]);
    }
    #[cfg(verus_only)]
    proof! {
        assert(remaining(*c,*p) =~= remaining(*old(c),*old(p)) + frame(old(cmd).unwrap(), *old(pos), key, n));
    }
    if done {
        complete(cmd, pos, receipt, end, *selected);
    } else {
        *pos += n;
    }
    Some(end)
}

// Only the last fragment transfers the command to a receipt.
#[cfg_attr(verus_only, verus_spec(ensures
    final(cmd).is_none(), *final(pos) == 0,
    *final(receipt) == if end { Some(selected) } else { *old(receipt) },
))]
pub(super) fn complete<P>(
    cmd: &mut Option<P>,
    pos: &mut usize,
    receipt: &mut Option<u64>,
    end: bool,
    selected: u64,
) {
    *cmd = None;
    *pos = 0;
    if end {
        *receipt = Some(selected);
    }
}

#[cfg_attr(verus_only, verus_spec(sent =>
    requires old(c).entry(), prefix(*old(c)).len() + 4 <= 16384, *old(selected) + 13 <= u64::MAX, streams::valid(*old(s)),
    ensures streams::valid(*final(s)), final(c).entry(), final(c).debt() == old(c).debt(),
        if sent {
            exists|n: u32| #[trigger] streams::coalesced(*old(s),*final(s),key,force,n) && n > 0 && {
                let stream = if key.is_some() { streams::key_id(key.unwrap()) } else { 0u32 };
                &&& prefix(*final(c)) == prefix(*old(c)) + header(8, 0, stream, 4) + seq![
                    (n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8]
                &&& *final(selected) == *old(selected) + 13
            }
        } else {
            &&& streams::coalesced(*old(s),*final(s),key,force,0)
            &&& *final(c) == *old(c) && *final(selected) == *old(selected)
        },
))]
pub(super) fn grant(
    c: &mut Batch,
    selected: &mut u64,
    s: &mut Streams,
    key: Option<Key>,
    force: bool,
) -> bool {
    let n = s.grant_coalesced(key, force);
    #[cfg(verus_only)]
    proof! { streams::grant_bounds(*old(s), *s, key, force, n); }
    if n == 0 {
        return false;
    }
    let stream = match key {
        Some(k) => k.id(),
        None => 0,
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "grant_shape checks the four bytes of the window increment"
    )]
    let increment = [(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8];
    #[cfg(verus_only)]
    proof! { crate::grant_shape(stream, n); }
    send(c, selected, 8, 0, stream, &increment);
    true
}
