//! A writer keeps this cursor even when the operation that drove it is gone.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Chunk<T> {
    pub(crate) bytes: Vec<u8>,
    pub(crate) sent: usize,
    pub(crate) unflushed: bool,
    pub(crate) messages: u64,
    pub(crate) closes: bool,
    pub(crate) deadline: Option<T>,
    pub(crate) late: bool,
}

#[cfg(verus_only)]
verus! {
impl<T> Chunk<T> {
    pub(crate) open spec fn rest(&self) -> Seq<u8> { self.bytes@.skip(self.sent as int) }
    pub(crate) open spec fn done(&self) -> bool { !self.unflushed && self.sent == self.bytes@.len() }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl<T> Chunk<T> {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.done(), r.bytes.len() == 0,
        r.messages == 0, !r.closes, r.deadline.is_none(), !r.late))]
    pub(crate) fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            sent: 0,
            unflushed: false,
            messages: 0,
            closes: false,
            deadline: None,
            late: false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.done()))]
    pub(crate) fn is_done(&self) -> bool {
        self.sent == self.bytes.len() && !self.unflushed
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == (self.unflushed && self.sent == self.bytes.len())))]
    pub(crate) fn flush_pending(&self) -> bool {
        self.unflushed && self.sent == self.bytes.len()
    }

    #[cfg_attr(verus_only, verus_spec(r => requires self.sent <= self.bytes.len(), ensures r@ == self.rest()))]
    pub(crate) fn remaining(&self) -> &[u8] {
        &self.bytes[self.sent..]
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).done(), ensures
        final(self).done(), final(self).bytes.len() == 0, r.len() == 0,
    ))]
    pub(crate) fn recycle(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        std::mem::swap(&mut self.bytes, &mut bytes);
        self.sent = 0;
        bytes.clear();
        bytes
    }

    #[cfg_attr(verus_only, verus_spec(requires old(self).done(), ensures
        final(self).sent == 0, final(self).bytes@ == bytes@, !final(self).unflushed,
        final(self).messages == messages, final(self).closes == closes,
        final(self).deadline.is_none(), !final(self).late,
    ))]
    pub(crate) fn install(&mut self, bytes: Vec<u8>, messages: u64, closes: bool) {
        *self = Self {
            bytes,
            sent: 0,
            unflushed: false,
            messages,
            closes,
            deadline: None,
            late: false,
        };
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).sent <= old(self).bytes.len(), ensures
        r == (0 < count <= old(self).rest().len()),
        !r ==> *final(self) == *old(self),
        r ==> final(self).sent == old(self).sent + count && final(self).unflushed &&
            final(self).bytes@ == old(self).bytes@ && final(self).rest() == old(self).rest().skip(count as int) &&
            final(self).messages == old(self).messages && final(self).closes == old(self).closes,
    ))]
    pub(crate) fn advance(&mut self, count: usize) -> bool {
        if count == 0 || count > self.bytes.len() - self.sent {
            return false;
        }
        self.sent += count;
        self.unflushed = true;
        #[cfg(verus_only)]
        proof! { assert(self.rest() =~= old(self).rest().skip(count as int)); }
        true
    }

    #[cfg_attr(verus_only, verus_spec(requires old(self).sent == old(self).bytes.len(), ensures
        final(self).done(), final(self).bytes@ == old(self).bytes@,
        *final(self) == (Self { unflushed: false, ..*old(self) }),
        *final(delivered) == old(self).messages, *final(closed) == (*old(closed) || old(self).closes),
    ))]
    pub(crate) fn flushed(&mut self, delivered: &mut u64, closed: &mut bool) {
        self.unflushed = false;
        *delivered = self.messages;
        *closed |= self.closes;
    }

    /// Take the result of a flush that was polled once without a limit. If it is done,
    /// this is the commit of a timed flush, which also retires its stall wait. Otherwise
    /// nothing changes and the timed wait goes on with it.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).sent == old(self).bytes.len(), ensures
        r == done,
        !done ==> *final(self) == *old(self) && *final(delivered) == *old(delivered) && *final(closed) == *old(closed),
        done ==> *final(self) == (Self { unflushed: false,
            deadline: if timed { None } else { old(self).deadline },
            late: !timed && old(self).late, ..*old(self) }),
        done ==> *final(delivered) == old(self).messages,
        done ==> *final(closed) == (*old(closed) || old(self).closes),
    ))]
    pub(crate) fn first_flush(
        &mut self,
        done: bool,
        timed: bool,
        delivered: &mut u64,
        closed: &mut bool,
    ) -> bool {
        if !done {
            return false;
        }
        if timed {
            self.deadline = None;
            self.late = false;
        }
        self.flushed(delivered, closed);
        true
    }
}
