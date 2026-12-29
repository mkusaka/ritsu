//! All transitions run under the mailbox lock. Close wins even against a late publisher.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub(super) enum Slot<T> {
    Empty,
    Ready(T),
    Sending,
    Flushed,
    Closed,
}
impl<T> Slot<T> {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        if *old(self) == Self::Empty {
            r == Ok(()) && *final(self) == Self::Ready(item)
        } else { r == Err(item) && *final(self) == *old(self) },
    ))]
    pub(super) fn publish(&mut self, item: T) -> Result<(), T> {
        if !matches!(self, Self::Empty) {
            return Err(item);
        }
        *self = Self::Ready(item);
        Ok(())
    }
    #[cfg_attr(verus_only, verus_spec(r => ensures
        match *old(self) {
            Self::Ready(item) => r == Some(item) && *final(self) == Self::Sending,
            _ => r.is_none() && *final(self) == *old(self),
        },
    ))]
    pub(super) fn take(&mut self) -> Option<T> {
        if !matches!(self, Self::Ready(_)) {
            return None;
        }
        let mut old = Self::Sending;
        std::mem::swap(self, &mut old);
        let Self::Ready(item) = old else {
            unreachable!()
        };
        Some(item)
    }
    #[cfg_attr(verus_only, verus_spec(ensures
        *final(self) == if *old(self) == Self::Sending { Self::Flushed } else { *old(self) },
    ))]
    pub(super) fn flush(&mut self) {
        if matches!(self, Self::Sending) {
            *self = Self::Flushed
        }
    }
    // Only END_STREAM uses this slot. Keep success distinct from abandonment on drop.
    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == Ok(true) <==> *self == Self::Flushed,
        r == Err(()) <==> *self == Self::Closed,
        r == Ok(false) <==> *self != Self::Flushed && *self != Self::Closed,
    ))]
    pub(super) fn receipt(&self) -> Result<bool, ()> {
        match self {
            Self::Closed => Err(()),
            Self::Flushed => Ok(true),
            _ => Ok(false),
        }
    }
    #[cfg_attr(verus_only, verus_spec(r => ensures *final(self) == Self::Closed, r == *old(self)))]
    pub(super) fn close(&mut self) -> Self {
        let mut old = Self::Closed;
        std::mem::swap(self, &mut old);
        old
    }
}
