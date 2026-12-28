//! Which address of a list is tried next, and when the answer is known.
//!
//! Addresses start in order. The caller starts one at the beginning, and another one each time the
//! delay since the last start is over or an attempt fails, if [`Attempts::may_start`] allows it.
#[cfg(verus_only)]
use vstd::prelude::*;

/// The most attempts at a time. A longer list goes on when one of them fails.
#[cfg_attr(verus_only, verus_verify)]
pub const MOST: usize = 8;

/// The attempts for one list. Those that run are `started - failed`.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub struct Attempts {
    pub addresses: usize,
    pub started: usize,
    pub failed: usize,
}

#[cfg(verus_only)]
verus! {
impl Attempts {
    pub open spec fn is_sound(&self) -> bool {
        &&& self.failed <= self.started <= self.addresses
        &&& self.started - self.failed <= MOST
        &&& self.failed < self.addresses
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Attempts {
    /// For a list that is not empty.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires addresses > 0,
        ensures out.is_sound(), out.addresses == addresses, out.started == 0, out.failed == 0,
    ))]
    pub fn new(addresses: usize) -> Self {
        Self {
            addresses,
            started: 0,
            failed: 0,
        }
    }

    /// Whether another one can start. If not, one runs, so that something ends the wait.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(),
        ensures
            out <==> self.started < self.addresses && self.started - self.failed < MOST,
            !out ==> self.failed < self.started,
    ))]
    pub fn may_start(&self) -> bool {
        self.started < self.addresses && self.started - self.failed < MOST
    }

    /// Start the next address and return its index.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).is_sound(), old(self).started < old(self).addresses, old(self).started - old(self).failed < MOST,
        ensures
            final(self).is_sound(), out == old(self).started,
            *final(self) == (Attempts { started: (old(self).started + 1) as usize, ..*old(self) }),
    ))]
    pub fn start(&mut self) -> usize {
        self.started += 1;
        self.started - 1
    }

    /// An attempt has ended. Returns the answer for the whole list, if this decides it: a success
    /// always, and a failure only after all others.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).is_sound(), old(self).failed < old(self).started,
        ensures
            result.is_ok() ==> out == Some(result) && *final(self) == *old(self),
            result.is_err() ==> *final(self) == (Attempts { failed: (old(self).failed + 1) as usize, ..*old(self) }),
            result.is_err() && old(self).failed + 1 == old(self).addresses ==> out == Some(result),
            result.is_err() && old(self).failed + 1 < old(self).addresses ==> out.is_none() && final(self).is_sound(),
    ))]
    pub fn finish<T, E>(&mut self, result: Result<T, E>) -> Option<Result<T, E>> {
        if result.is_err() {
            self.failed += 1;
            if self.failed < self.addresses {
                return None;
            }
        }
        Some(result)
    }
}
