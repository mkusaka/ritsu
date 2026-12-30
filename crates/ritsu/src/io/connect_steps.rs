//! Which address of a list is tried next, and when the answer is known.
//!
//! Starts count positions in the interleaved order. The caller starts one at the beginning, and another one each time the
//! delay since the last start is over or an attempt fails, if [`Attempts::may_start`] allows it.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
use super::v6;
use std::net::SocketAddr;

/// Two forward scans, one per family. Even a mixed list needs no scratch buffer.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub struct Order {
    pub prefer_v6: bool,
    pub preferred: usize,
    pub fallback: usize,
}

#[cfg(verus_only)]
verus! {
impl Order {
    pub open spec fn left(self, a: Seq<SocketAddr>, i: int) -> bool {
        0 <= i < a.len() && i >= (if v6(a[i]) == self.prefer_v6 { self.preferred } else { self.fallback })
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Order {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.prefer_v6 == v6(first), out.preferred == 0, out.fallback == 0,
    ))]
    pub fn new(first: SocketAddr) -> Self {
        Self {
            prefer_v6: first.is_ipv6(),
            preferred: 0,
            fallback: 0,
        }
    }

    #[cfg_attr(verus_only, verus_spec(i =>
        requires start <= a.len(),
        ensures start <= i <= a.len(), i < a.len() ==> v6(a@[i as int]) == family,
            forall|j:int| start <= j < i ==> v6(#[trigger] a@[j]) != family,
    ))]
    fn find(a: &[SocketAddr], start: usize, family: bool) -> usize {
        let mut i = start;
        #[cfg_attr(verus_only, verus_spec(
            invariant start <= i <= a.len(),
                forall|j:int| start <= j < i ==> v6(#[trigger] a@[j]) != family,
            decreases a.len() - i,
        ))]
        while i < a.len() && a[i].is_ipv6() != family {
            i += 1;
        }
        i
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.preferred <= a.len(), self.fallback <= a.len(),
        ensures match out {
            None => forall|j:int| !self.left(a@, j),
            Some((i, next)) => {
                &&& self.left(a@, i as int)
                &&& next.prefer_v6 != v6(a@[i as int])
                &&& next.preferred <= a.len() && next.fallback <= a.len()
                &&& next.preferred + next.fallback > self.preferred + self.fallback
                &&& forall|j:int| next.left(a@, j) <==> self.left(a@, j) && j != i
                &&& forall|j:int| self.left(a@, j) && v6(a@[j]) == v6(a@[i as int]) ==> i <= j
                &&& forall|j:int| self.left(a@, j) && v6(a@[j]) == self.prefer_v6 ==> v6(a@[i as int]) == self.prefer_v6
            },
        },
    ))]
    pub fn next(self, a: &[SocketAddr]) -> Option<(usize, Self)> {
        let i = Self::find(a, self.preferred, self.prefer_v6);
        if i < a.len() {
            return Some((
                i,
                Self {
                    prefer_v6: !self.prefer_v6,
                    preferred: self.fallback,
                    fallback: i + 1,
                },
            ));
        }
        let j = Self::find(a, self.fallback, !self.prefer_v6);
        if j < a.len() {
            Some((
                j,
                Self {
                    preferred: i,
                    fallback: j + 1,
                    ..self
                },
            ))
        } else {
            None
        }
    }
}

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
