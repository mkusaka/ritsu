//! Request body steps under the mailbox lock.
use super::slot::Slot;
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) const PAGE: usize = 16384;

#[cfg(verus_only)]
verus! {
pub(super) open spec fn unread<T>(q: Seq<(Vec<u8>, T)>, start: int) -> Seq<u8>
    decreases q.len(),
{
    if q.len() == 0 { Seq::empty() }
    else { q[0].0@.skip(start) + unread(q.skip(1), 0) }
}

pub(super) open spec fn positioned<T>(q: Seq<(Vec<u8>, T)>, start: int) -> bool {
    if q.len() == 0 { start == 0 } else { 0 <= start < q[0].0.len() && positioned_tail(q) }
}

pub(super) open spec fn positioned_tail<T>(q: Seq<(Vec<u8>, T)>) -> bool {
    forall|i: int| 1 <= i < q.len() ==> #[trigger] q[i].0.len() > 0
}

pub(super) proof fn append<T>(q: Seq<(Vec<u8>, T)>, at: int, p: (Vec<u8>, T))
    requires positioned(q,at), p.0.len() > 0,
    ensures positioned(q.push(p),at), unread(q.push(p),at) == unread(q,at) + p.0@,
    decreases q.len(),
{
    reveal_with_fuel(unread, 2);
    if q.len() == 0 {
        assert(q.push(p).skip(1) =~= Seq::empty());
        assert(p.0@.skip(0) =~= p.0@);
    } else {
        advance(q,at,q[0].0.len()-at);
        append(q.skip(1),0,p);
        assert(q.push(p).skip(1) =~= q.skip(1).push(p));
        assert((q[0].0@.skip(at) + unread(q.skip(1),0)) + p.0@ =~=
            q[0].0@.skip(at) + (unread(q.skip(1),0) + p.0@));
    }
    assert forall|i:int| 1 <= i < q.push(p).len() implies q.push(p)[i].0.len() > 0 by {
        if i < q.len() { assert(q.push(p)[i] == q[i]); }
    }
}

pub(super) proof fn extend<T>(q: Seq<(Vec<u8>, T)>, at: int, p: (Vec<u8>, T), b: Seq<u8>)
    requires positioned(q,at), q.len() > 0, p.0@ == q.last().0@ + b,
    ensures positioned(q.drop_last().push(p),at),
        unread(q.drop_last().push(p),at) == unread(q,at) + b,
{
    reveal_with_fuel(unread, 2);
    let rest = q.drop_last();
    if q.len() == 1 {
        assert(rest.push(p).skip(1) =~= q.skip(1));
        assert(p.0@.skip(at) =~= q[0].0@.skip(at) + b);
    } else {
        assert forall|i:int| 1 <= i < rest.len() implies rest[i].0.len() > 0 by {
            assert(rest[i] == q[i]);
        }
        assert(rest.push(q.last()) =~= q);
        append(rest,at,q.last());
        append(rest,at,p);
        assert((unread(rest,at) + q.last().0@) + b =~= unread(rest,at) + p.0@);
    }
}

pub(super) proof fn advance<T>(q: Seq<(Vec<u8>, T)>, start: int, n: int)
    requires positioned(q,start), q.len() > 0, 0 <= n <= q[0].0.len() - start,
    ensures ({
        let full = start + n == q[0].0.len();
        let rest = if full { q.skip(1) } else { q };
        let at = if full { 0int } else { start + n };
        &&& positioned(rest,at)
        &&& unread(q,start) == q[0].0@.subrange(start,start+n) + unread(rest,at)
    }),
{
    let p = q[0].0@;
    if start+n == p.len() {
        assert forall|i: int| 0 <= i < q.skip(1).len() implies q.skip(1)[i].0.len() > 0 by {
            assert(q.skip(1)[i] == q[i+1]);
        }
        assert(p.subrange(start,start+n) =~= p.skip(start));
    } else {
        assert(p.skip(start) + unread(q.skip(1),0) =~=
            p.subrange(start,start+n) + (p.skip(start+n) + unread(q.skip(1),0)));
    }
}
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_err() == (lost || slot is Closed),
))]
pub(super) fn readable<T>(lost: bool, slot: &Slot<T>) -> Result<(), ()> {
    if lost || matches!(slot, Slot::Closed) {
        Err(())
    } else {
        Ok(())
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r == (now >= expires || slot is Closed || (returned && finished)),
))]
pub(super) fn retire<T>(
    slot: &Slot<T>,
    now: u64,
    expires: u64,
    returned: bool,
    finished: bool,
) -> bool {
    matches!(slot, Slot::Closed) || now >= expires || (returned && finished)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires positioned(old(pages)@,offset as int),
        forall|i:int| 0 <= i < old(pages)@.len() ==> old(pages)@[i].0.len() <= PAGE,
        reserve.requires(()),
    ensures r.is_err() ==> final(pages)@.len() == 0,
        r.is_ok() ==> positioned(final(pages)@,offset as int)
            && unread(final(pages)@,offset as int) == unread(old(pages)@,offset as int) + bytes@,
        forall|i:int| 0 <= i < final(pages)@.len() ==> final(pages)@[i].0.len() <= PAGE,
))]
pub(super) fn push<T>(
    pages: &mut VecDeque<(Vec<u8>, T)>,
    #[allow(unused_variables)] offset: usize,
    bytes: &[u8],
    reserve: impl Fn() -> Option<T>,
) -> Result<(), ()> {
    let mut rest = bytes;
    #[cfg_attr(verus_only, verus_spec(invariant
        positioned(pages@,offset as int),
        forall|i:int| 0 <= i < pages@.len() ==> pages@[i].0.len() <= PAGE,
        unread(pages@,offset as int) + rest@ == unread(old(pages)@,offset as int) + bytes@,
        reserve.requires(()),
        decreases rest.len(),
    ))]
    while !rest.is_empty() {
        #[cfg(verus_only)]
        proof_decl! { let ghost before = pages@; }
        #[allow(clippy::len_zero)]
        let fresh = pages.len() == 0 || pages[pages.len() - 1].0.len() == PAGE;
        if fresh {
            let Some(charge) = reserve() else {
                // Never publish a partially copied frame before reset.
                pages.clear();
                return Err(());
            };
            pages.push_back((Vec::with_capacity(PAGE), charge));
        }
        let last = pages.len() - 1;
        let tail = &mut pages[last].0;
        let n = rest.len().min(PAGE - tail.len());
        tail.extend_from_slice(&rest[..n]);
        #[cfg(verus_only)]
        proof! {
            let p = pages@.last();
            if fresh {
                assert(pages@ =~= before.push(p));
                append(before,offset as int,p);
            } else {
                assert(pages@ =~= before.drop_last().push(p));
                assert(rest@.take(n as int) =~= rest@.subrange(0,n as int));
                assert(p.0@ =~= before.last().0@ + rest@.take(n as int));
                extend(before,offset as int,p,rest@.take(n as int));
            }
            assert forall|i:int| 0 <= i < pages@.len() implies pages@[i].0.len() <= PAGE by {
                if i < last { assert(pages@[i] == before[i]); }
            }
            assert(unread(pages@,offset as int) + rest@.skip(n as int) =~=
                unread(before,offset as int) + rest@);
        }
        rest = &rest[n..];
    }
    Ok(())
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires positioned(old(pages)@,*old(offset) as int),
        *old(through) + unread(old(pages)@,*old(offset) as int).len() <= u32::MAX,
    ensures positioned(final(pages)@,*final(offset) as int),
        final(dst)@.len() == old(dst)@.len(),
        final(pages)@ == old(pages)@ || final(pages)@ == old(pages)@.skip(1),
        r.is_none() == (old(dst)@.len() != 0 && old(pages)@.len() == 0 && !eof),
        ({
            let n = *final(through) - *old(through);
            &&& 0 <= n <= old(dst)@.len()
            &&& r == (if r.is_none() { None } else { Some(n as usize) })
            &&& (n > 0) == (old(dst)@.len() > 0 && old(pages)@.len() > 0)
            &&& final(dst)@.skip(n) == old(dst)@.skip(n)
            &&& unread(old(pages)@,*old(offset) as int) == final(dst)@.take(n) + unread(final(pages)@,*final(offset) as int)
        }),
))]
#[allow(clippy::len_zero)] // Verus models deque length, not is_empty.
pub(super) fn read<T>(
    pages: &mut VecDeque<(Vec<u8>, T)>,
    offset: &mut usize,
    through: &mut u32,
    eof: bool,
    dst: &mut [u8],
) -> Option<usize> {
    if dst.is_empty() {
        return Some(0);
    }
    if pages.len() == 0 {
        return if eof { Some(0) } else { None };
    }
    let (page, _) = &pages[0];
    let n = dst.len().min(page.len() - *offset);
    dst[..n].copy_from_slice(&page[*offset..*offset + n]);
    #[cfg(verus_only)]
    proof! {
        advance(pages@,*offset as int,n as int);
        assert(dst@.take(n as int) =~= page@.subrange(*offset as int,*offset+n));
        assert(dst@.skip(n as int) =~= old(dst)@.skip(n as int));
    }
    *offset += n;
    *through += n as u32;
    if *offset == page.len() {
        pages.pop_front();
        *offset = 0;
    }
    Some(n)
}

#[cfg_attr(verus_only, verus_spec(lost =>
    ensures lost == (!eof || old(pages)@.len() != 0), final(pages)@.len() == 0,
))]
#[allow(clippy::len_zero)] // As above.
pub(super) fn discard<T>(pages: &mut VecDeque<(Vec<u8>, T)>, eof: bool) -> bool {
    let lost = !eof || pages.len() != 0;
    pages.clear();
    lost
}
