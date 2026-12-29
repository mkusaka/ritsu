//! Term accounting. Return displaced values for disposal outside the lock.
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// Advance past the last member actually selected. A short batch finishes the scan.
#[inline]
#[cfg_attr(verus_only, verus_spec(more =>
    requires tasks.len() <= most, most > 0,
    ensures more == (tasks.len() == most),
        *final(last) == (if tasks.len() == 0 { *old(last) } else { Some(tasks@.last().0) }),
))]
pub(crate) fn advance<T>(last: &mut Option<usize>, tasks: &[(usize, T)], most: usize) -> bool {
    if let Some(task) = tasks.last() {
        *last = Some(task.0);
    }
    tasks.len() == most
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct State<T, W> {
    pub(super) members: BTreeMap<usize, T>,
    pub(super) next: u64,
    pub(super) waiting: BTreeMap<u64, W>,
}

#[cfg(verus_only)]
verus! {
impl<T, W> State<T, W> {
    pub(super) open spec fn valid(&self) -> bool {
        &&& btree_map_wf(&self.members)
        &&& btree_map_wf(&self.waiting)
        &&& forall|i: u64| #[trigger] self.waiting@.contains_key(i) ==> 0 < i <= self.next
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl<T, W> State<T, W> {
    #[cfg_attr(verus_only, verus_spec(s => ensures s.valid(), s.next == 0,
        s.members@ == Map::<usize,T>::empty(), s.waiting@ == Map::<u64,W>::empty(),
    ))]
    pub(super) fn new() -> Self {
        Self {
            members: BTreeMap::new(),
            next: 0,
            waiting: BTreeMap::new(),
        }
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), over || !old(self).members@.contains_key(number),
        ensures final(self).valid(), final(self).waiting@ == old(self).waiting@,
            final(self).next == old(self).next,
            over ==> out == Err(member) && *final(self) == *old(self),
            !over ==> out == Ok(None) && final(self).members@ == old(self).members@.insert(number, member),
    ))]
    pub(super) fn enter(&mut self, over: bool, number: usize, member: T) -> Result<Option<T>, T> {
        if over {
            return Err(member);
        }
        Ok(self.members.insert(number, member))
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).waiting@ == old(self).waiting@,
            final(self).next == old(self).next,
            final(self).members@ == old(self).members@.remove(number),
            out == (if old(self).members@.contains_key(number) { Some(old(self).members@[number]) } else { None }),
    ))]
    pub(super) fn leave(&mut self, number: usize) -> Option<T> {
        self.members.remove(&number)
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(batch =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).members@ == old(self).members@,
            final(self).next == old(self).next, batch@ == old(self).waiting@,
            final(self).waiting@ == Map::<u64,W>::empty(),
    ))]
    pub(super) fn detach(&mut self) -> BTreeMap<u64, W> {
        let mut batch = BTreeMap::new();
        std::mem::swap(&mut self.waiting, &mut batch);
        batch
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
            !over && old(place).is_none() ==> old(self).next < u64::MAX,
            old(place).is_some() ==> 0 < old(place).unwrap() <= old(self).next,
        ensures final(self).valid(), final(self).members@ == old(self).members@,
            over ==> out == Err(waker) && *final(self) == *old(self) && *final(place) == *old(place),
            !over ==> final(place).is_some()
                && final(self).next == old(self).next + (if old(place).is_none() { 1int } else { 0int })
                && final(place).unwrap() == (if old(place).is_some() { old(place).unwrap() } else { final(self).next })
                && final(self).waiting@ == old(self).waiting@.insert(final(place).unwrap(), waker)
                && out == Ok(if old(self).waiting@.contains_key(final(place).unwrap()) {
                    Some(old(self).waiting@[final(place).unwrap()])
                } else { None }),
    ))]
    pub(super) fn register(
        &mut self,
        over: bool,
        place: &mut Option<u64>,
        waker: W,
    ) -> Result<Option<W>, W> {
        if over {
            return Err(waker);
        }
        let id = match *place {
            Some(id) => id,
            None => {
                self.next += 1;
                *place = Some(self.next);
                self.next
            }
        };
        Ok(self.waiting.insert(id, waker))
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).members@ == old(self).members@,
            final(self).next == old(self).next, final(self).waiting@ == old(self).waiting@.remove(id),
            out == (if old(self).waiting@.contains_key(id) { Some(old(self).waiting@[id]) } else { None }),
    ))]
    pub(super) fn withdraw(&mut self, id: u64) -> Option<W> {
        self.waiting.remove(&id)
    }
}
