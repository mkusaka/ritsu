#[cfg(verus_only)]
use vstd::prelude::*;

/// Room for one record of maximum size with its header and expansion.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) const INPUT: usize = 18 * 1024;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Window {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Window {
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
