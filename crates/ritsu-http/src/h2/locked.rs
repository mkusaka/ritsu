//! The terminal slot follows both nonfinal commands in FIFO order.
use super::{output, slot::Slot};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(super) open spec fn packed<T>(q: [Option<T>; 2]) -> bool {
    q[1].is_some() ==> q[0].is_some()
}
pub(super) open spec fn one<T>(o: Option<T>) -> Seq<T> {
    match o { Some(t) => seq![t], None => Seq::empty() }
}
pub(super) open spec fn waiting<T>(q: [Option<T>; 2], s: Slot<T>) -> Seq<T> {
    one(q[0]) + one(q[1]) + match s { Slot::Ready(t) => seq![t], _ => Seq::empty() }
}
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires packed(*old(q)), *old(s) == Slot::Empty, end || old(q)[1].is_none(),
    ensures r == Ok(if end { Some(mail) } else { None }), packed(*final(q)),
        waiting(*final(q), *final(s)) == waiting(*old(q), *old(s)).push(cmd),
        stored(*final(q),*final(s)) == stored(*old(q),*old(s)) + output::bytes(cmd).len(),
        if end { *final(q) == *old(q) && *final(s) == Slot::Ready(cmd) } else { *final(s) == Slot::Empty },
))]
pub(super) fn enqueue<'a, T, M>(
    mail: &'a M,
    q: &mut [Option<T>; 2],
    s: &mut Slot<T>,
    cmd: T,
    end: bool,
) -> Result<Option<&'a M>, T> {
    if end {
        match s.publish(cmd) {
            Ok(()) => Ok(Some(mail)),
            Err(item) => Err(item),
        }
    } else {
        let index = if q[0].is_some() { 1 } else { 0 };
        q[index] = Some(cmd);
        Ok(None)
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires packed(*old(q)),
    ensures packed(*final(q)),
        waiting(*old(q), *old(s)) == one(r) + waiting(*final(q), *final(s)),
        stored(*old(q),*old(s)) == size(r) + stored(*final(q),*final(s)),
        r.is_none() == (waiting(*old(q), *old(s)).len() == 0),
        old(q)[0].is_none() ==> match *old(s) { Slot::Ready(item) => r == Some(item), _ => r.is_none() },
        *final(s) == if old(q)[0].is_none() && *old(s) is Ready { Slot::Sending } else { *old(s) },
))]
pub(super) fn dequeue<T>(q: &mut [Option<T>; 2], s: &mut Slot<T>) -> Option<T> {
    if q[0].is_some() {
        let mut next = q[1].take();
        std::mem::swap(&mut q[0], &mut next);
        next
    } else {
        s.take()
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    *final(s) == Slot::Closed, final(q)[0].is_none(), final(q)[1].is_none(),
    r == (*old(s), *old(q)), waiting(*final(q), *final(s)).len() == 0,
))]
pub(super) fn close<T>(q: &mut [Option<T>; 2], s: &mut Slot<T>) -> (Slot<T>, [Option<T>; 2]) {
    let mut old = [None, None];
    std::mem::swap(q, &mut old);
    (s.close(), old)
}

#[cfg(verus_only)]
verus! {
pub(super) open spec fn size<P>(p: Option<P>) -> nat {
    match p { None => 0, Some(a) => output::bytes(a).len() }
}
pub(super) open spec fn stored<P>(q: [Option<P>;2], s: Slot<P>) -> nat {
    size(q[0]) + size(q[1]) + match s { Slot::Ready(a) => output::bytes(a).len(), _ => 0nat }
}
}

#[cfg_attr(verus_only, verus_spec(n => ensures n == size(*p)))]
fn length<P: output::Payload>(p: &Option<P>) -> usize {
    match p {
        None => 0,
        Some(cmd) => cmd.data().len(),
    }
}

// Called with an empty terminal slot. Active includes both wire owners.
#[cfg_attr(verus_only, verus_spec(r =>
    requires active + stored(*q,Slot::Empty) <= 32768, n <= 16384,
    ensures r == (active + stored(*q,Slot::Empty) + n <= 32768 && (end || q[1].is_none())),
))]
pub(super) fn room<P: output::Payload>(
    q: &[Option<P>; 2],
    active: usize,
    n: usize,
    end: bool,
) -> bool {
    active + length(&q[0]) + length(&q[1]) + n <= 32768 && (end || q[1].is_none())
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires packed(*old(q)), held <= *old(active), *old(active) + stored(*old(q),*old(s)) <= 32768,
    ensures packed(*final(q)), *final(active) == held + size(r),
        waiting(*old(q), *old(s)) == one(r) + waiting(*final(q), *final(s)),
        *final(active) + stored(*final(q),*final(s)) == held + stored(*old(q),*old(s)) <= 32768,
))]
pub(super) fn activate<P: output::Payload>(
    q: &mut [Option<P>; 2],
    s: &mut Slot<P>,
    active: &mut usize,
    held: usize,
) -> Option<P> {
    let next = dequeue(q, s);
    *active = held + length(&next);
    next
}

// A notification is not a receipt. Keep the terminal borrow until resolution.
#[cfg_attr(verus_only, verus_spec(r => ensures
    r == Err(()) <==> *s == Slot::Closed,
    r == Ok(None) <==> *s == Slot::Flushed,
    r == Ok(Some(mail)) <==> *s != Slot::Closed && *s != Slot::Flushed,
))]
pub(super) fn finish<'a, M, T>(mail: &'a M, s: &Slot<T>) -> Result<Option<&'a M>, ()> {
    match s.receipt() {
        Ok(false) => Ok(Some(mail)),
        Ok(true) => Ok(None),
        Err(()) => Err(()),
    }
}

// Driver-owned: claim a covered end before taking the mailbox lock.
#[cfg_attr(verus_only, verus_spec(r => ensures
    r == (old(end).is_some() && old(end).unwrap() <= flushed),
    *final(end) == if r { None } else { *old(end) },
))]
pub(super) fn take_covered(end: &mut Option<u64>, flushed: u64) -> bool {
    if let Some(n) = *end {
        if n <= flushed {
            *end = None;
            return true;
        }
    }
    false
}
