use std::{future::Future, task::Poll};
#[cfg(verus_only)]
use vstd::{future::*, prelude::*};

#[cfg(verus_only)]
verus! {
pub(crate) uninterp spec fn received<S>(reader:S) -> Seq<u8>;
pub(crate) open spec fn unread(w: Window, bytes: Seq<u8>) -> Seq<u8> {
    bytes.subrange(w.start as int, w.end as int)
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) trait Input<E>: Sized {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(bytes).len() == INPUT,
        ensures final(bytes).len() == INPUT,
            match out {
                Poll::Ready(Ok(n)) => n <= INPUT && received(*final(self)) == received(*old(self)) + final(bytes)@.take(n as int),
                _ => received(*final(self)) == received(*old(self)),
            },
    ))]
    fn read(&mut self, bytes: &mut [u8]) -> Poll<Result<usize, E>>;
}

/// Room for one record of maximum size with its header and expansion.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) const INPUT: usize = 18 * 1024;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Window {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Window {
    /// Constructing the read future does not poll it. A nonempty window
    /// bypasses the read altogether; no await separates success and refill.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).start <= old(self).end <= INPUT,
            pending.obeys_future_laws(), pending@.is_ok() ==> pending@->Ok_0 <= INPUT,
        ensures final(self).start <= final(self).end <= INPUT,
            if old(self).start < old(self).end { out == Ok(()) && *final(self) == *old(self) }
            else { match pending@ {
                Ok(n) => out == Ok(()) && final(self).start == 0 && final(self).end == n,
                Err(e) => out == Err(e) && *final(self) == *old(self),
            } },
    ))]
    pub(crate) async fn fill_window<E, F: Future<Output = Result<usize, E>>>(
        &mut self,
        pending: F,
    ) -> Result<(), E> {
        if self.empty() {
            let count = pending.await?;
            self.refill(count);
        }
        Ok(())
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).start <= old(self).end <= INPUT, old(bytes).len() == INPUT,
        ensures final(bytes).len() == INPUT, final(self).start <= final(self).end <= INPUT,
            unread(*final(self), final(bytes)@) == unread(*old(self), old(bytes)@)
                + received(*final(reader)).skip(received(*old(reader)).len() as int),
            received(*old(reader)).is_prefix_of(received(*final(reader))),
            old(self).start < old(self).end ==> *final(self) == *old(self) && final(bytes)@ == old(bytes)@ && out == Poll::Ready(Ok(())),
            out != Poll::Ready(Ok(())) ==> *final(self) == *old(self) && received(*final(reader)) == received(*old(reader)),
    ))]
    pub(crate) fn poll_fill<E, S: Input<E>>(
        &mut self,
        reader: &mut S,
        bytes: &mut [u8],
    ) -> Poll<Result<(), E>> {
        if self.empty() {
            match reader.read(bytes) {
                Poll::Ready(Ok(n)) => self.refill(n),
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Pending => return Poll::Pending,
            }
        }
        Poll::Ready(Ok(()))
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.start <= self.end,
        ensures out == (self.start == self.end),
    ))]
    pub(crate) fn empty(&self) -> bool {
        self.start == self.end
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).start == old(self).end, count <= INPUT,
        ensures final(self).start == 0, final(self).end == count,
    ))]
    pub(crate) fn refill(&mut self, count: usize) {
        self.end = count;
        self.start = 0;
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.start <= self.end <= input.len(),
        ensures out@ == input@.subrange(self.start as int, self.end as int),
    ))]
    pub(crate) fn input<'a>(&self, input: &'a [u8]) -> &'a [u8] {
        &input[self.start..self.end]
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).start <= old(self).end <= INPUT, count <= old(self).end - old(self).start,
        ensures final(self).start == old(self).start + count,
            final(self).start <= final(self).end, final(self).end == old(self).end,
    ))]
    pub(crate) fn consume(&mut self, count: usize) {
        self.start = self.end.min(self.start + count);
    }
}
